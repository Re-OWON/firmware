#!/usr/bin/env python3
"""Is every document in the menu of the documentation pages, and every file of the menu there?

    python scripts/check-docs-menu.py        no arguments; needs the packages of docs/requirements-docs.txt

Reads docs/mkdocs.yml and the names of the Markdown files in docs/; writes nothing. Zensical itself does not check this.
Exit 0 = yes, 1 = no, the files are listed; 2 = wrong usage.
"""
import sys
from pathlib import Path

import pathspec
import yaml


def menu_files(entries):
    """The Markdown files that a "nav" list names, at any depth."""
    for entry in entries:
        for target in entry.values() if isinstance(entry, dict) else [entry]:
            if isinstance(target, list):
                yield from menu_files(target)
            elif "://" not in target:
                yield target


def main():
    if len(sys.argv) > 1:
        print(__doc__, file=sys.stderr)
        return 2
    docs = Path(__file__).resolve().parent.parent / "docs"
    config = yaml.safe_load((docs / "mkdocs.yml").read_text())
    left_out = pathspec.GitIgnoreSpec.from_lines(config["exclude_docs"].splitlines())
    pages = {p.relative_to(docs).as_posix() for p in docs.rglob("*.md")}
    pages = {p for p in pages if not left_out.match_file(p)}
    menu = set(menu_files(config["nav"]))
    for page in sorted(pages - menu):
        print(f"docs/{page} is not in the menu (nav in mkdocs.yml)")
    for page in sorted(menu - pages):
        print(f"the menu names {page}, which is no page of docs/")
    return int(pages != menu)


if __name__ == "__main__":
    sys.exit(main())
