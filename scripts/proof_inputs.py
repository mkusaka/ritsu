"""Find the files that a Rust or Verus root can read."""
import os
from pathlib import Path
import re

INCLUDE = re.compile(r'include(?:_str|_bytes)?!\s*[({\[]\s*"([^"]+)"|\bpath\s*=\s*"([^"]+)"')
MODULE = re.compile(r"\bmod\s+(\w+)\s*;")


def reached(starts, cache):
    """Files that these roots can read, by a scan that may only include too many.

    It also follows include! inside macro definitions and inactive cfg, and
    keeps every location where a module could live.
    """
    seen, queue = set(), [Path(os.path.normpath(start)) for start in starts]
    while queue:
        path = queue.pop()
        if path in seen or not path.is_file():
            continue
        seen.add(path)
        if path.suffix != ".rs":
            continue
        if path not in cache:
            text = path.read_text()
            found = [path.parent / (a or b) for a, b in INCLUDE.findall(text)]
            for name in MODULE.findall(text):
                for base in (path.parent, path.parent / path.stem):
                    found += [base / f"{name}.rs", base / name / "mod.rs"]
            cache[path] = [Path(os.path.normpath(p)) for p in found]
        queue += cache[path]
    return seen


def shared(root):
    """The main checkout of a worktree. All worktrees keep passes and answers there."""
    link = Path(root) / ".git"
    if link.is_file():
        folder = Path(link.read_text().split("gitdir:", 1)[1].strip())
        if folder.parent.name == "worktrees" and (folder.parents[2] / ".tools").is_dir():
            return folder.parents[2]
    return Path(root)
