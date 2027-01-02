#!/usr/bin/env python3
"""Pin repository links in crate READMEs before tagging a release."""
import argparse
import re
from pathlib import Path

TAG = r'v\d+\.\d+\.\d+(?:-[\w.-]+)?'
LINK = re.compile(rf'(https://github\.com/mkusaka/ritsu/(?:blob|tree|raw)/'
                  rf'|https://raw\.githubusercontent\.com/mkusaka/ritsu/)(?:main|{TAG})(?=/)')


def pin(text, tag):
    return LINK.sub(lambda match: match[1] + tag, text)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tag', help='release tag, for example v1.0.0')
    parser.add_argument('--check', action='store_true', help='fail instead of rewriting')
    args = parser.parse_args()
    if not re.fullmatch(TAG, args.tag):
        parser.error('expected a version tag such as v1.0.0 or v1.0.0-rc.1')
    root = Path(__file__).resolve().parents[1]
    stale = []
    for readme in sorted(root.glob('crates/*/README.md')):
        text = readme.read_text(encoding='utf-8')
        pinned = pin(text, args.tag)
        if text != pinned:
            if args.check:
                stale.append(str(readme.relative_to(root)))
            else:
                readme.write_text(pinned, encoding='utf-8')
    if stale:
        parser.exit(1, f'Links not pinned to {args.tag}: {", ".join(stale)}\n')


if __name__ == '__main__':
    main()
