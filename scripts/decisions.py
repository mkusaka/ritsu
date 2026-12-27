"""Check the decision log.

    python3 scripts/decisions.py

Every row of docs/decisions.md needs the next number, a date, a topic, a known
status, a reason and a link. A replaced decision names its successor. Every
detail page is linked by the row with its number. Links to files and headings have to resolve.
Links to the web are not opened.
"""
from datetime import date
from pathlib import Path
import re
import sys

INDEX = Path("docs/decisions.md")
PAGES = Path("docs/decisions")
TEMPLATE = "template.md"
MAX_LINES = 45
STATUS = re.compile(r"adopted|rejected|open|replaced by (\d{4})")
LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
FENCE = re.compile(r"^```.*?^```$", re.M | re.S)


def anchors(text):
    """Return the anchors that GitHub gives to the headings of a page."""
    found = set()
    for heading in re.findall(r"^#+ +(.+?) *$", FENCE.sub("", text), re.M):
        heading = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading)
        base = re.sub(r"[^\w\- ]", "", heading.lower()).replace(" ", "-")
        name, copies = base, 0
        while name in found:
            copies += 1
            name = f"{base}-{copies}"
        found.add(name)
    return found


def check_links(page, text):
    for link in LINK.findall(FENCE.sub("", text)):
        if link.startswith("https://"):
            continue
        path, _, anchor = link.partition("#")
        target = page.parent / path if path else page
        if not target.exists():
            yield f"{page.name}: no such file: {link}"
        elif anchor and anchor not in anchors(target.read_text()):
            yield f"{page.name}: no such heading: {link}"


def check(root):
    """Yield a message for each problem."""
    index = root / INDEX
    text = index.read_text()
    yield from check_links(index, text)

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


if __name__ == "__main__":
    problems = list(check(Path(__file__).resolve().parent.parent))
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        raise SystemExit("See docs/decisions.md for the rules of the log")
