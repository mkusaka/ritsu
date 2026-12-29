# What CI runs

Every check is a suite of [scripts/check.sh](../scripts/check.sh), so
`bash scripts/check.sh NAME` repeats it on your machine. The Checks workflow
decides which suites a commit can affect and packs them into few jobs.

| Job | What it does |
| --- | --- |
| `first` | [Decides](../scripts/ci-select.py) and runs the checks that take seconds: the selection itself, proof coverage, the decision log, unused dependencies, copied functions, and advisories if a manifest changed |
| One job for several suites | [Runs](../scripts/ci-run.py) them all, even if one fails, and reports each by name |
| `windows` | Clippy and tests on Windows |

A page in docs ends with the first job. The other jobs wait only for the
decision. A failure of a quick check does not stop them. They live in
[suites.yml](../.github/workflows/suites.yml), which only the Checks workflow
calls.

## The scarce resource

All repositories of the account share 40 jobs, 5 of them on macOS. A snapshot
on 2026-12-27 showed 41 running and 192 waiting jobs. Only 5 and 12 of them
belonged to Ritsu. So the time until a result depends on how many jobs have to
wait for a slot, and on how many wait one after another, more than on runner
minutes.

- Suites that share builds or stored answers form a group, and groups fill a
  job up to seven minutes. The setup of a job takes about half a minute.
- The first job starts at once for every push. The suites of one push run at a
  time, and only the newest push waits for them. GitHub ends the ones in between
  before they take a slot. The newest one covers them. It decides again when its
  turn comes, and runs everything that has not passed until then.
- **A turn is never cut short.** However many pushes arrive, the suites that run
  end, and then the newest push has its turn. So every push has a complete result
  after at most two turns, its own or that of a newer push which covers it.
- A job that gets its slot late tests the newest commit of main then. The
  summary names the commit. If CI itself changed in between, it keeps its own.
- [macOS](../.github/workflows/macos.yml) is a workflow of its own, and nothing
  waits for it. It starts for files with code for macOS and once a day. The
  summary of every push says if macOS has not passed with these files.
  **Green Checks say nothing about macOS.**
- On a push the two demo servers share one machine. They then take about half as
  many uploads and downloads. Messages, restarts and all assertions stay the
  same, and the daily run gives each server a machine for itself.
- Checks waits mostly for itself. In the runs of main from 2026-12-27 20:35 to
  2026-12-28 16:43 UTC the first job waited 215 minutes for the run before and 44
  for a runner. So shorter jobs help twice, and measurements need not give way.
- Measurements take turns, and each uses at most three jobs at a time.
- Only [multicore.yml](../.github/workflows/multicore.yml) may use the paid
  runners of Ubicloud, for [measurements with many workers](multicore.md). It
  starts only by hand, one run at a time, with at most 60 minutes for a job and
  no secrets. A quick check fails if another workflow names these runners.

## Cost of a push

Before is the state at 5f126d95, with one job for each suite and its own
workflow for some. The minutes come from jobs of 2026-12-27.

| Change | Jobs before | Jobs after | Runner minutes before | After |
| --- | ---: | ---: | ---: | ---: |
| One page in docs | 3 | 1 | 0.8 | 0.6 |
| crates/ritsu-http/src/serve.rs | 21 | 5 | 54 | 31 |
| crates/ritsu/src/runtime/vacancy.rs | 28 | 7 | 64 | 42 |
| Everything on Linux and Windows, nothing reused | 27 | 9 | 104 | 86 |

Rows two and three contained a macOS job before. These changes no longer start
it. The last row compares the daily run with the first run of the new workflow,
which also repeats Autobahn, TLS duplex, fuzzing, the TCP comparison and the
development compiler.

A simulation of ten pushes in ten minutes shows when the tenth has all its
results. Every push changes the same file, and a number of slots is free for
Ritsu.

| Change | Free slots | Minutes before | After | Jobs before | After |
| --- | ---: | ---: | ---: | ---: | ---: |
| HTTP | 2 | 77 | 29 | 91 | 9 |
| HTTP | 5 | 29 | 14 | 91 | 10 |
| HTTP | 20 | 13 | 14 | 126 | 10 |
| Runtime | 2 | 92 | 22 | 112 | 10 |
| Runtime | 5 | 31 | 11 | 110 | 14 |
| Runtime | 20 | 14 | 11 | 187 | 14 |

With many free slots the wait hardly changes, because fewer jobs also run less
side by side. The runtime rows assume that most answers of the verifier are
reused. Then the proof suites take about 2 minutes. If a change reaches every
proof, they take 23.

## The rule

Each suite has a key, a hash of its input files, its part of `check.sh`, the
released compilers and the format of the script. A suite is skipped only if
exactly the same inputs passed before, on main or on the same pull request.

- A cancelled run records nothing. The next push runs the suite again, however
  many commits later.
- A suite that builds packages reads them and everything they name by path.
  Files that they include from elsewhere count too. A change of the HTTP crate
  selects no Miri suite, because nothing that Miri builds depends on it.
- Proofs and their controls read the sources and proofs of the three core
  crates, what the proofs of other crates include, and the scripts that the
  suite starts.
- Tests, benchmarks and examples count for the suites that build their own
  package. Cargo does not compile them for a package that depends on it.
- A manifest of a crate counts for the suites that build the crate, for the
  advisories and for the development compiler. What it changes for others is in
  `Cargo.lock`.
- A file that no rule knows is an input of every suite. So are `ci.yml`,
  `suites.yml`, lock files and shared scripts. Helpers that only a person starts
  are listed in the script, and a test checks that no suite names them.
- Markdown pages, measurements and licenses are inputs only if a source
  includes or a script names them. The README files of the HTTP, TLS and
  WebSocket crates are doc tests, so they count.
- Fuzzing, Autobahn, TLS duplex and the TCP comparison are long and rarely
  find anything. Only the files that they are about start them on a push, for
  example `crates/ritsu-ws` for Autobahn. The daily runs cover the rest.
- Without an answer from GitHub about earlier results, every suite runs.

## Before a branch lands

Several branches land one after another behind one lock. So the slow checks run
before that, with [landing.py](../scripts/landing.py) in the checkout of the
branch:

```sh
python3 scripts/landing.py                 # what the commits since origin/main can affect
python3 scripts/landing.py --pending       # only name what has not passed
```

- **What has to pass:** the tests, examples and doc examples of `stable`, for the
  changed packages first and then for those that build on them, and `models`.
  Each runs only if a file that it reads has changed. The files come from the
  same rules as in CI. The first failure ends the run.
- **Controls that must pass even under load:** a change to a suite command,
  a script it calls or an input named by that script requires the suite.
  Removing or moving any possible input also requires it, because scripts
  can build paths from variables. This applies to `liveness`, `runtime-controls`,
  `io-controls`, `storage-controls`, `weak-even` and `weak-odd`.
- **What gets three minutes:** other affected control suites. A
  change of ordinary code rarely changes what they refuse, and without stored
  answers they take up to 13 minutes each. What is not finished is left to CI,
  and its answers stay for the next try. One branch at a time runs them, and
  nobody if the load is above five for each processor.
- **Nothing runs twice.** A pass is stored under the contents of the files, the
  command and the compiler. After a rebase only that runs again whose files the
  new commits of main have changed. All worktrees share these passes and the
  answers of the verifier. They lie in `.tools` of the main checkout.
- **Space:** a check starts only with 25 GB free. It waits up to 30 minutes for
  that and says so.
- The last line names the affected suites that are left to CI.

## Results

The last step of a job stores an empty cache entry. Its name holds the commit
and the key of every suite, with an exclamation mark if it failed. GitHub lists
such names in one request, so nothing else has to be stored or permitted. An
entry of another branch does not count. Entries live for seven days, and the
daily complete run renews them.

For every failure the job prints since which commit the suite fails, and the
commits that changed its inputs since the last pass.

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

## The daily runs

| Workflow | What |
| --- | --- |
| Checks | Every suite, without earlier passes and stored answers. If one fails although its inputs had passed, the report says that selection would have skipped it. Then an input is missing in the script or the check is unstable |
| macOS readiness | The macOS suite |
| [Fuzzing](../.github/workflows/fuzz.yml) | 20 minutes for each target. A push takes one |
| [TLS duplex progress](../.github/workflows/duplex.yml) | 6 minutes for each case. A push takes one |
| [Deep checks](../.github/workflows/deep-checks.yml) | More seeds, the thread sanitizer and mutations, see [checking](checking.md) |
| [Long soak](../.github/workflows/core-soak.yml) | By hand only: the [task core](core-soak.md) under mixed load for hours |

If the last daily run of one of them failed, the first job of every push shows
an error with a link until a later run passes. Endurance runs and measurements
start only by hand.

```sh
gh workflow run ci.yml                  # every suite
gh workflow run ci.yml -f full=false    # what a push would run
python3 scripts/ci-select.py --explain origin/main
```

The daily run also traces the proof, Miri, Cargo and io_uring suites with
strace. A suite fails there if it opens a tracked file that is not among its
inputs. After a change of the rules start it with
`gh workflow run ci.yml -f audit=true`. The first audit on 2026-12-27 found one
missing file in 15 suites.

## Changing a suite

A new suite needs a part in `check.sh` and a row in `ci-select.py` with its
group, its inputs and its usual minutes.
[scripts/test-ci-select.py](../scripts/test-ci-select.py) holds a table of
example changes and the suites that they must select. Add a line there with
every new rule. It runs before each push and in the first job. It also fails if
a file with code for macOS does not start the macOS workflow.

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

## Dependencies

[scripts/shear.sh](../scripts/shear.sh) runs
[cargo-shear](https://github.com/Boshen/cargo-shear) on every lock file, and
[scripts/deny.sh](../scripts/deny.sh) runs cargo-deny. Both take the list from
git. An exception needs its reason in a comment next to it.
