# Working on Ritsu

- Write code, comments, documentation, and commits in English.
- Read docs/design.md, docs/plan.md and the latest docs/progress.md entry first.
- Read and follow [CONTRIBUTING.md](CONTRIBUTING.md) before choosing an approach. For architecture and performance work, define evaluation criteria before measuring and record reusable findings.
- Split independent tasks by the ownership table in docs/plan.md. Give workers separate checkouts or disjoint paths. Share protocol changes before implementation. Only the integrator updates main. Check the remote head before each push and preserve concurrent work. Never force push.
- Use `python3 scripts/ir-debug.py SYMBOL` or `FILE:LINE:COL` as documented in [IR debugging](docs/ir-debug.md)
  to explain release cost sites, inlining, callers, and async state before changing hot code.
- Provision the environment once using README.md. Reuse the Cargo cache. Run targeted tests while editing, use bash scripts/check.sh fast for Ohm iteration, and let full Checks on CI judge the integrated change. Use official stable for measurements.
- Before pushing a working branch, run formatting, `python3 scripts/decisions.py`, the staged secret scan, and targeted tests or the proof module you changed. The Mac became the bottleneck: `bash scripts/check.sh affected` is optional, not a push gate. Dispatch full Checks on CI with its normal runner policy. Only a candidate revision with green full Checks can land on main.
- The integrator keeps docs/status.md current: what is in work, open problems, progress and what waits for the owner. Finished work leaves that page. Other workers report changes and do not edit it.
- Record decisions in docs/decisions.md. A commit that changes a default, an algorithm, a data structure or an API design adds or updates a row there, with numbers and the reason. Do the same for an idea that was tried and dropped, even if no code remains. Follow the rules at the top of that page and run python3 scripts/decisions.py.
- Keep each commit independently reviewable. Update docs/progress.md at milestone boundaries with reproducible evidence, trust assumptions and the next open question. Distinguish model checks, executable proofs, tests and performance observations.
- When using the GitHub tree API, derive the base tree from the exact current head. Never infer the tree ID from a previous session. If no tree ID is available, reconstruct the full tracked snapshot from a verified inventory at that head. Check the resulting commit diff for unrelated changes before updating the ref.
