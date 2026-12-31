"""Read the functions, macros and modules of a Rust file from its text, without a compiler."""
import re

EVENT = re.compile(
    r"\bmacro_rules!\s*(?P<define>\w+)\s*[{(]"
    r"|\bmod\s+(?P<mod>\w+)\s*(?P<open>[;{])"
    r"|\bfn\s+(?P<fn>\w+)"
    r"|(?<![\w$])(?P<call>\w+)\s*!\s*[({\[]"
)
LITERAL = re.compile(
    r"//[^\n]*|/\*|b?r(?P<hash>#*)\".*?\"(?P=hash)"
    r"|b?\"(?:[^\"\\]|\\.)*\"|b?'(?:[^'\\\n]|\\[^\n][^'\n]*)'",
    re.S,
)


def blank(text):
    """Replace comments and literals by spaces without moving offsets."""
    out, position = [], 0
    while match := LITERAL.search(text, position):
        end = match.end()
        if match.group() == "/*":
            depth = 1
            while depth and (token := re.compile(r"/\*|\*/").search(text, end)):
                depth += 1 if token.group() == "/*" else -1
                end = token.end()
            if depth:
                end = len(text)
        out.append(text[position:match.start()])
        out.append(re.sub(r"[^\n]", " ", text[match.start():end]))
        position = end
    return "".join(out) + text[position:]


def close(code, start):
    """Return the offset after the group that opens at start."""
    depth = 0
    for match in re.compile(r"[({\[\])}]").finditer(code, start):
        depth += 1 if match.group() in "({[" else -1
        if depth == 0:
            return match.end()
    return len(code)


def body(code, start):
    """Find a function body, skipping its signature. None for a declaration."""
    depth = 0
    for match in re.compile(r"[({\[\])};]").finditer(code, start):
        token = match.group()
        if token == "{" and depth == 0:
            return match.start(), close(code, match.start())
        if token == ";" and depth == 0:
            return None
        if token in "({[":
            depth += 1
        elif token != ";":
            depth -= 1
            if depth < 0:
                return None
    return None


class Source:
    """The includes, modules, macros and functions of one file, in order."""

    def __init__(self, path):
        text = path.read_text()
        self.path, self.code = path, blank(text)
        self.events, self.macros, self.functions = [], {}, []
        definition = 0
        for match in EVENT.finditer(self.code):
            start, end = match.span()
            if name := match["define"]:
                definition = close(self.code, end - 1)
                inner = re.findall(r"(?<![\w$])(\w+)!\s*[({\[]", self.code[end:definition])
                self.macros[name] = set(inner)
                self.events.append(("define", start, definition, name))
            elif name := match["fn"]:
                if span := body(self.code, end):
                    self.functions.append((name, start, *span, start < definition))
            elif start < definition:
                continue
            elif name := match["mod"]:
                attributes = re.search(r"(?:#\[[^\]]*\]\s*|pub(?:\([^)]*\))?\s*)*$", self.code[:start])
                attributes = text[attributes.start():start]
                override = re.search(r'path\s*=\s*(?:r#*)?"([^"]*)"', attributes)
                inline = match["open"] == "{"
                stop = close(self.code, end - 1) if inline else end
                # Drop negated conditions, then look for a required one.
                gate = re.sub(r"not\s*\((?:[^()]|\([^()]*\))*\)", "", attributes)
                if re.search(r"cfg\s*\(\s*(?:all\s*\(\s*)?kani\b", gate):
                    dev = "kani"  # None of the roots indexed here enables Kani.
                else:
                    dev = "test" if re.search(r"cfg\s*\([^\]]*\btest\b", gate) else None
                feature = re.search(r'cfg\s*\([^\]]*feature\s*=\s*"([^"]*)"', gate)
                self.events.append(
                    ("mod", start, stop, name, inline, override and override[1], dev, feature and feature[1])
                )
            elif match["call"] == "include":
                if target := re.match(r'\s*(?:r#*)?"([^"]*)"', text[end:]):
                    self.events.append(("include", start, end, target[1]))
            else:
                arguments = self.code[end:close(self.code, end - 1) - 1]
                passed = re.findall(r"\w+", arguments) if re.fullmatch(r"[\s\w,]*", arguments) else []
                self.events.append(("call", start, end, match["call"], passed))
        self.tests = [(e[1], e[2], e[6]) for e in self.events if e[0] == "mod" and e[4] and e[6]]

    def tested(self, offset, production=True):
        return any(start <= offset < end for start, end, dev in self.tests if production or dev == "kani")
