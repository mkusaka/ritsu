"""Decide which CI suites a commit can affect.

    python3 scripts/ci-select.py [--full]           print the decision for HEAD
    python3 scripts/ci-select.py --explain REV      suites whose inputs differ from REV

Each suite has a key, a hash of its input files, the compilers and this format.
CI stores a pass under that key, so a suite runs unless exactly the same inputs
already passed. A cancelled run stores nothing, and the next one catches up. A
file that no rule knows is an input of every suite. See docs/ci.md.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
# Change this to forget every stored pass.
FORMAT = "1"
SUITES = [
    "stable", "runtime-proofs", "library-proofs", "models", "liveness", "runtime-controls", "io-controls",
    "storage-controls", "comparison", "features", "uring", "miri-memory", "miri-tasks", "miri-sync", "miri-io",
]
# Prose and recorded measurements. They matter only where code names them.
RECORDS = (".md", ".csv", ".png", ".svg")
CODE = (".rs", ".py", ".sh", ".yml", ".toml", ".go")
# Its table names pages and files only as examples.
EXAMPLES = "scripts/test-ci-select.py"
COMMENT = re.compile(r"^\s*(?://|#(?![!\[])).*$", re.M)
CHANNELS = "https://static.rust-lang.org/dist/channel-rust-{}-date.txt"


def git(*arguments):
    return subprocess.run(["git", *arguments], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout


def tree(revision="HEAD"):
    """Every tracked file with its mode and content hash."""
    files = {}
    for entry in filter(None, git("ls-tree", "-r", "-z", "--full-tree", revision).split("\0")):
        head, path = entry.split("\t", 1)
        mode, _, blob = head.split()
        files[path] = f"{mode} {blob}"
    return files


def is_record(path):
    return path.endswith(RECORDS) or path.split("/")[-1].startswith("LICENSE")


class Tree:
    """The files of one commit and which of them each suite reads."""
    def __init__(self, files, read, words=None):
        self.files, self.read = files, read
        # Names used in code, by file content, so that trees can share them.
        self.words = {} if words is None else words
        used = set()
        for path in files:
            if path.endswith(CODE) and path != EXAMPLES:
                used |= self.named(path)
        self.unread = {p for p in files if is_record(p) and p.split("/")[-1] not in used}

    def named(self, path):
        """Words in a code file. Lines with only a comment do not count.

        A name before the period of a sentence keeps the period, so it is no use.
        """
        entry = path, self.files[path]
        if entry not in self.words:
            self.words[entry] = set(re.findall(r"[\w.-]+", COMMENT.sub("", self.read(path))))
        return self.words[entry]

    def inputs(self, suite):
        """The files that can change the result of a suite."""
        return self.files.keys() - self.unread


def key(suite, source, tools):
    lines = [FORMAT, suite, *tools] + [f"{source.files[path]} {path}" for path in sorted(source.inputs(suite))]
    return f"passed-{suite}-{hashlib.sha256(chr(10).join(lines).encode()).hexdigest()}"


def toolchains():
    """The floating compilers. CI installs whatever these channels name today."""
    dates = [urllib.request.urlopen(CHANNELS.format(c), timeout=30).read().decode().strip() for c in ("stable", "nightly")]
    return {"stable": dates[0], "nightly": dates[1]}


def passed(name):
    """Whether GitHub stores this pass for main or for the ref under test."""
    repository, ref = os.environ["GITHUB_REPOSITORY"], os.environ.get("GITHUB_REF")
    request = urllib.request.Request(
        f"{os.environ.get('GITHUB_API_URL', 'https://api.github.com')}/repos/{repository}/actions/caches?"
        + urllib.parse.urlencode({"key": name}),
        headers={"Authorization": f"Bearer {os.environ['GITHUB_TOKEN']}", "Accept": "application/vnd.github+json"},
    )
    with urllib.request.urlopen(request, timeout=30) as answer:
        caches = json.load(answer)["actions_caches"]
    # A pull request can store passes too, but only for itself.
    return any(c["key"] == name and c["ref"] in ("refs/heads/main", ref) for c in caches)


def decide(keys, known, full):
    """Suites to run and suites that already passed with the same inputs."""
    same = [suite for suite in keys if known(keys[suite])]
    return [s for s in keys if full or s not in same], same


def known_or_run(name):
    try:
        return passed(name)
    except (OSError, KeyError, ValueError) as error:
        # Without an answer the suite runs.
        print(f"No answer for {name}: {error}", file=sys.stderr)
        return False


def main(arguments):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--explain", metavar="REV")
    options = parser.parse_args(arguments)
    read = lambda path: (ROOT / path).read_text(errors="replace")
    source = Tree(tree(), read)
    if options.explain:
        files, old = source.files, tree(options.explain)
        moved = {p for p in files.keys() | old.keys() if files.get(p) != old.get(p)}
        for suite in SUITES:
            reads = source.inputs(suite)
            # A deleted file has no rule left, so it counts everywhere unless it was a record.
            hits = sorted(p for p in moved if p in reads or (p not in files and not is_record(p)))
            print(f"{suite}: {len(hits)} changed inputs" + "".join(f"\n  {p}" for p in hits[:5]))
        return 0
    dates = toolchains()
    keys = {
        suite: key(suite, source, [dates["stable"], os.environ.get("ImageOS", ""),
                                     *([dates["nightly"]] if suite.startswith("miri-") else [])])
        for suite in SUITES
    }
    known = known_or_run if "GITHUB_TOKEN" in os.environ else lambda name: False
    chosen_suites, same = decide(keys, known, options.full)
    rows = [f"| {s} | {'run' if s in chosen_suites else 'skip'} | {'same inputs passed' if s in same else 'no pass with these inputs'} |"
            for s in SUITES]
    summary = "\n".join(["| Suite | Decision | Reason |", "| --- | --- | --- |", *rows]) + "\n"
    print(summary)
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a") as file:
            print("matrix=" + json.dumps([{"suite": s, "key": keys[s]} for s in chosen_suites]), file=file)
            print("same=" + json.dumps(same), file=file)
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as file:
            file.write(summary)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
