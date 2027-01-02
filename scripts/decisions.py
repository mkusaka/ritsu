"""Check the decision log.

    python3 scripts/decisions.py

Every row of docs/decisions.md needs the next number, a date, a topic, a known
status, a reason and a link. A replaced decision names its successor. Every
detail page is linked by the row with its number. Links to files and headings have to resolve.
Relative links in tracked Markdown pages and trial board page coverage are checked too.
Links to the web are not opened.

    python3 scripts/decisions.py --number origin/main

Gives each row that this branch has added the next number that is free there, after a
rebase on it. Branches in parallel take the same number, and the table is merged by
union, so then both rows are there with one number. This also renames the pages of these
rows and corrects what the branch says about them. It stages the result, commits nothing
and prints a line only if something has changed.
"""
from datetime import date
from pathlib import Path
import re
import subprocess
import sys

INDEX = Path("docs/decisions.md")
PAGES = Path("docs/decisions")
BOARD = Path("docs/trials/README.md")
HISTORY = BOARD.with_name("history.md")
TEMPLATE = "template.md"
MAX_LINES = 45
STATUS = re.compile(r"adopted|rejected|open|replaced by (\d{4})")
LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
FENCE = re.compile(r"^```.*?^```$", re.M | re.S)


def anchors(text):
    """Return the anchors that GitHub gives to the headings of a page."""
    text = FENCE.sub("", text)
    found = set()
    for heading in re.findall(r"^#+ +(.+?) *$", text, re.M):
        heading = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading)
        base = re.sub(r"[^\w\- ]", "", heading.lower()).replace(" ", "-")
        name, copies = base, 0
        while name in found:
            copies += 1
            name = f"{base}-{copies}"
        found.add(name)
    return found | set(re.findall(r'<a (?:id|name)="([^"]+)">', text))


def check_links(page, text):
    for link in LINK.findall(FENCE.sub("", text)):
        if link.startswith("https://"):
            continue
        path, _, anchor = link.partition("#")
        target = page.parent / path if path else page
        if not target.exists():
            yield f"{page}: no such file: {link}"
        elif anchor and target.suffix == ".md" and anchor not in anchors(target.read_text()):
            yield f"{page}: no such heading: {link}"
        elif anchor and (lines := re.fullmatch(r"L(\d+)(?:-L(\d+))?", anchor)):
            first, last = int(lines[1]), int(lines[2] or lines[1])
            if not 1 <= first <= last <= len(target.read_text().splitlines()):
                yield f"{page}: no such line range: {link}"


def check_pages(root):
    # shortcut: inline Markdown links and local anchors; extend if local reference links are used.
    pages = subprocess.check_output(["git", "ls-files", "-z", "--", "*.md"], cwd=root, text=True)
    for name in filter(None, pages.split("\0")):
        page = Path(name)
        if page not in (INDEX, BOARD, HISTORY) and page.parent != PAGES and (root / page).is_file():
            yield from check_links(root / page, (root / page).read_text())


def check_trials(root):
    board = root / BOARD
    if not board.parent.is_dir():
        return
    linked, ideas = set(), set()
    for name in (BOARD, HISTORY):
        index = root / name
        if not index.is_file():
            yield f"{name}: trial index missing"
            continue
        text = index.read_text()
        yield from check_links(index, text)
        for row in re.findall(r"^\| `[^`]+` \|.*$", text, re.M):
            cells = row.strip().strip("|").split("|")
            idea = cells[0].strip()
            if idea in ideas:
                yield f"{name}: duplicate trial ID {idea}"
            ideas.add(idea)
            if len(cells) != 8:
                yield f"{name}: {idea} needs 8 cells"
                continue
            linked.update((index.parent / link.partition("#")[0]).resolve()
                          for link in LINK.findall(cells[6]) if not link.startswith("https://"))
    for page in sorted(board.parent.glob("*.md")):
        if page.name in (board.name, HISTORY.name):
            continue
        yield from check_links(page, page.read_text())
        if page.name != "TEMPLATE.md" and page.resolve() not in linked:
            yield f"{BOARD}: no trial row for {page.name}"


def check(root):
    """Yield a message for each problem."""
    index = root / INDEX
    text = index.read_text()
    yield from check_links(index, text)
    yield from check_trials(root)

    rows, successors, linked = [], {}, set()
    for line in text.splitlines():
        if not re.match(r"\|\s*\d", line):
            continue
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        number = cells[0]
        if len(cells) != 6:
            yield f"{number}: expected 6 cells, found {len(cells)}"
            continue
        _, day, topic, status, reason, links = cells
        rows.append(number)
        if number != f"{len(rows):04}":
            yield f"{number}: expected number {len(rows):04}"
        try:
            if date.fromisoformat(day).isoformat() != day:
                raise ValueError
        except ValueError:
            yield f"{number}: not a date: {day}"
        if not topic or not reason:
            yield f"{number}: topic or reason is empty"
        match = STATUS.fullmatch(status)
        if not match:
            yield f"{number}: unknown status: {status}"
        elif match[1]:
            successors[number] = match[1]
        targets = LINK.findall(links)
        if not targets:
            yield f"{number}: no link"
        for target in targets:
            if target.startswith("decisions/"):
                name = target.partition("#")[0].removeprefix("decisions/")
                linked.add((number, name))
    if not rows:
        yield "the index has no rows"

    for number, successor in successors.items():
        if successor not in rows:
            yield f"{number}: successor {successor} does not exist"
        seen = {number}
        while successor in successors and successor not in seen:
            seen.add(successor)
            successor = successors[successor]
        if successor in seen:
            yield f"{number}: its successors form a circle"

    for page in sorted((root / PAGES).glob("*.md")):
        text = page.read_text()
        if page.name == TEMPLATE:
            continue
        yield from check_links(page, text)
        if (page.name[:4], page.name) not in linked:
            yield f"{page.name}: row {page.name[:4]} does not link this page"
        if not re.fullmatch(r"\d{4}-[a-z0-9-]+\.md", page.name):
            yield f"{page.name}: expected a name like 0001-short-name.md"
        elif not text.startswith(f"# {page.name[:4]} "):
            yield f"{page.name}: the title has to start with {page.name[:4]}"
        if len(text.splitlines()) > MAX_LINES:
            yield f"{page.name}: longer than {MAX_LINES} lines"


ROW = re.compile(r"\| *(\d{4}) *\|")


def topic(row):
    return row.split("|")[3].strip()


def added(rows, old, was_there, never_changed):
    """Return the rows of the log, and by number those that the branch adds.

    The merge by union keeps both versions if two branches change rows next to each other.
    """
    kept, new = {}, {}
    landed = {row[ROW.match(row).end():] for row in old.values()}
    for row in rows:
        number = ROW.match(row)[1]
        if row != old.get(number) and row[ROW.match(row).end():] in landed:
            continue  # It is there under the number that it got when it landed.
        if number in old and (old[number] not in rows or topic(old[number]) == topic(row)):
            if row == old[number]:
                kept.setdefault(number, row)
            elif old[number] in rows and was_there(row):
                pass  # The version before a change on main.
            elif old[number] in rows and not never_changed(number):
                raise SystemExit(f"{number}: main and this branch changed this row, keep one version")
            else:
                kept[number] = row
        elif number in new and topic(new[number]) != topic(row):
            raise SystemExit(f"{number}: this branch adds two rows with this number")
        else:
            # A later commit of the branch can have changed the row. The merge keeps both.
            new[number] = row
    return [kept[number] for number in sorted(kept)], new


def renumber(root, base):
    """Give the rows that `base` lacks the next numbers. Returns a line for each change."""

    def git(*arguments, check=True):
        command = ["git", "-C", str(root), *arguments]
        return subprocess.run(command, check=check, capture_output=True, text=True).stdout

    lines = (root / INDEX).read_text().splitlines()
    at = [place for place, line in enumerate(lines) if ROW.match(line)]
    rows = [lines[place] for place in at]
    old = {ROW.match(line)[1]: line for line in git("show", f"{base}:{INDEX}").splitlines() if ROW.match(line)}

    def history(*search):
        return git("log", "--format=%h", *search, base, "--", str(INDEX)).split()

    kept, new = added(rows, old, lambda row: history("-S", row),
                      lambda number: len(history("-G", rf"^\| {number} \|")) == 1)
    numbers = {number: f"{len(old) + place:04}" for place, number in enumerate(new, 1)}
    in_place = rows == kept + list(new.values()) and at[-1] - at[0] == len(at) - 1
    if in_place and all(number == free for number, free in numbers.items()):
        return []
    # Only rows move, whatever the merge has put between them.
    others = [line for line in lines[at[0]:] if not ROW.match(line)]
    (root / INDEX).write_text("\n".join(lines[:at[0]] + kept + list(new.values()) + others) + "\n")

    pages = {}
    for number, row in new.items():
        for name in re.findall(rf"decisions/({number}-[a-z0-9-]+\.md)", row):
            pages[name] = numbers[number] + name[4:]
    # All at once, because one new name can be the old name of another page.
    texts = {name: (root / PAGES / name).read_text() for name in pages if (root / PAGES / name).exists()}
    for name in texts:
        git("rm", "-q", "--cached", f"{PAGES}/{name}", check=False)
        (root / PAGES / name).unlink()
    for name, text in texts.items():
        (root / PAGES / pages[name]).write_text(text)

    # Other pages have numbers of other kinds.
    mention = r"(?:(?<=[Dd]ecision )|(?<=[Rr]ow )|(?<=replaced by ))"

    def corrected(line, in_log):
        for name in pages:
            line = line.replace(name, f"\0{pages[name]}")
        numeral = ("" if in_log else mention) + r"(?<![\w\0])(\d{4})\b"
        return re.sub(numeral, lambda match: numbers.get(match[1], match[1]), line).replace("\0", "")

    changed = set(git("diff", "--name-only", "--diff-filter=d", base).split("\n")) - {""}
    changed |= {f"{PAGES}/{pages[name]}" for name in texts}
    for name in sorted(changed):
        path = root / name
        try:
            text = path.read_text()
        except (UnicodeDecodeError, FileNotFoundError, IsADirectoryError):
            continue
        # A NUL marks what is done below, and only a binary file has one.
        if "\0" in text:
            continue
        # Only what the branch says can mean its own rows by these numbers.
        there = set(git("show", f"{base}:{name}", check=False).splitlines())
        in_log = name == str(INDEX) or name.startswith(f"{PAGES}/")
        result = "".join(line if line.rstrip("\n") in there else corrected(line, in_log)
                         for line in text.splitlines(keepends=True))
        if result != text:
            path.write_text(result)
        git("add", "--", name)
    return [f"Decision {number} is {free}" for number, free in numbers.items() if number != free] or ["Moved rows only"]


def main(arguments):
    root = Path(__file__).resolve().parent.parent
    if arguments[:1] == ["--number"] and len(arguments) == 2:
        for change in renumber(root, arguments[1]):
            print(change)
    elif arguments:
        raise SystemExit(__doc__)
    problems = list(check(root))
    if not arguments:
        problems.extend(check_pages(root))
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        raise SystemExit("See docs/decisions.md for the rules of the log")


if __name__ == "__main__":
    main(sys.argv[1:])
