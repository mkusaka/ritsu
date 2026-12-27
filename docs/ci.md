# What CI runs

The Checks workflow first decides which suites of `scripts/check.sh` a commit
can affect. [scripts/ci-select.py](../scripts/ci-select.py) makes the decision
and writes a table with the reasons to the summary of the run.

The same decision covers the workflows for macOS, Windows, stress, the demo
service and weak memory. `ci.yml` calls them. A matrix leg that passed is not
repeated because another leg failed. The workflows with their own path filter,
such as fuzzing and Autobahn, start on their own.

## Cost of a push

Runner minutes on 2026-12-27, from the median of each job. Before is the
selection by path filters alone, after is this page.

| Change | Before | After | Longest job after |
| --- | ---: | ---: | ---: |
| One page in docs | 51.5 | 0.8 | 0.4 |
| crates/ritsu-http/src/serve.rs | 73.0 | 35.7 | 7.1 |
| crates/ritsu/src/runtime/vacancy.rs | 98.5 | 60.5 | 7.1 |

- The second and third row include the job for allocation counts, 4 minutes.
  It was added that day and is not in the numbers before. The HTTP row also
  gained the stress suites, about 9 minutes. They use the crate, but the old
  filter did not start them.
- The third row assumes that most answers of the verifier are reused. If a
  change reaches every proof, the proof suites need about 42 minutes instead
  of 7.
- What remains is mostly time that a test chooses to run. The two demo jobs
  hold their load for 5 minutes each, and the io_uring soak takes 3 minutes.

## The rule

Each suite has a key, a hash of its input files, the released compilers and the
format of the script. A suite that passes stores its key. It is skipped only
if exactly the same inputs passed before, on main or on the same pull request.

- A cancelled or failed run stores nothing. The next push runs the suite again,
  however many commits later.
- A suite that builds packages reads them and everything they name by path.
  Files that they include from elsewhere count too. A change of the HTTP crate
  selects no Miri suite, because nothing that Miri builds depends on it.
- Proofs and their controls read the sources and proofs of the three core
  crates, what the proofs of other crates include, and the scripts that the
  suite starts.
- A file that no rule knows is an input of every suite. So are this workflow,
  manifests, lock files and shared scripts.
- Markdown pages, measurements and licenses are inputs only if a source
  includes or a script names them. The README files of the HTTP, TLS and
  WebSocket crates are doc tests, so they count.
- Without an answer from GitHub about stored passes, every suite runs.

Pushes can follow each other faster than a suite runs. A queued job looks for a
pass once more when it starts, and stops if the job before it passed the same
inputs.

GitHub deletes a stored pass that nothing used for seven days. The suite then
runs once more.

## Answers of the verifier

A selected suite does not repeat every proof.
[scripts/cached-verus.py](../scripts/cached-verus.py) stands in front of Verus
and stores each answer under a hash of the options, the verifier and all files
that it reads. This also covers the negative controls, because a control calls
the same verifier on a mutated copy. The script still makes the copy and checks
the message, so a control that no longer finds its line fails as before.

The files come from a scan of includes and modules. The compiler lists what it
really read, and an answer is stored only if the scan had all of it. Crashes
and exceeded resource limits are never stored. `RITSU_PROOF_FRESH=1` ignores
stored answers, and `RITSU_VERUS_LOG=file` notes what happened to each call.

## The complete run

Every suite runs once a day and on request, and ignores all earlier passes. If
a suite fails there although its inputs had passed, the job `failures` names it.
Either an input is missing in the script or the check is unstable.

For every failure on main that job also prints since which commit the suite
fails, and the commits that changed its inputs since the last pass.

```sh
gh workflow run ci.yml
python3 scripts/ci-select.py --explain origin/main
```

The daily run also traces the suites of `scripts/check.sh` with strace. A suite
fails there if it opens a tracked file that is not among its inputs. After a
change of the rules start it with `gh workflow run ci.yml -f audit=true`. The
first audit on 2026-12-27 found one missing file in 15 suites.

### Why not an existing tool

- [guppy's determinator](https://github.com/guppy-rs/guppy/tree/main/tools/determinator)
  selects packages in the same way. It ignores README files by default and
  needs a rule for every file that a package includes from outside. Here these
  are most Loom tests and proofs, and they live in separate workspaces.
- nextest has the filter `rdeps()`. It selects packages, not changes.
- [cargo-difftests](https://github.com/dnbln/cargo-difftests) selects tests by
  coverage. It needs nightly and had no push since 2024. Coverage also misses
  constants, types and the schedules that a changed atomic allows. A change in
  `ritsu` therefore runs all tests of `ritsu`.

## Builds

Jobs build without incremental state and debug info. For the tests of the
workspace this took 183 instead of 316 CPU seconds and 0.8 instead of 3.6 GB
on 2026-12-27. There is no cache of build results. Third-party crates are only
59 of the 183 seconds, about 15 seconds of a job before the download.

## Measurements

Workflows such as `timers.yml` start only by hand and are not part of the selection. That
one prints how late timers of the prototype fire on Linux and macOS, how long a task waits
behind a long turn, and counts system calls on Linux:

```sh
gh workflow run timers.yml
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
