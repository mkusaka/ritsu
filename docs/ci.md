# What CI runs

The Checks workflow first decides which suites of `scripts/check.sh` a commit
can affect. [scripts/ci-select.py](../scripts/ci-select.py) makes the decision
and writes a table with the reasons to the summary of the run.

## The rule

Each suite has a key, a hash of its input files, the released compilers and the
format of the script. A suite that passes stores its key. It is skipped only
if exactly the same inputs passed before, on main or on the same pull request.

- A cancelled or failed run stores nothing. The next push runs the suite again,
  however many commits later.
- A file that no rule knows is an input of every suite. So are workflows,
  scripts, manifests and lock files.
- Markdown pages, measurements and licenses are inputs only if code names them.
  The README files of the HTTP, TLS and WebSocket crates are doc tests, so they
  count.
- Without an answer from GitHub about stored passes, every suite runs.

GitHub deletes a stored pass that nothing used for seven days. The suite then
runs once more.

## The complete run

Every suite runs once a day and on request, and ignores all earlier passes. If
a suite fails there although its inputs had passed, the job `missed` names it.
Either an input is missing in the script or the check is unstable.

```sh
gh workflow run ci.yml
python3 scripts/ci-select.py --explain origin/main
```

## Changing the selection

[scripts/test-ci-select.py](../scripts/test-ci-select.py) holds a table of
example changes and the suites that they must select. Add a line there with
every new rule. It runs before each decision.

## Dependencies

[scripts/shear.sh](../scripts/shear.sh) runs
[cargo-shear](https://github.com/Boshen/cargo-shear) on every lock file, and
[scripts/deny.sh](../scripts/deny.sh) runs cargo-deny. Both take the list from
git. There are no exceptions for cargo-shear. A new one needs its reason in a
comment next to it.
