#!/usr/bin/env python3
"""Is every document in the menu of the documentation pages, and every file of the menu there?

    python scripts/check-docs-menu.py        no arguments; needs the packages of requirements-docs.txt

Reads mkdocs.yml and the names of the Markdown files in its docs_dir; writes nothing. Zensical itself does not check this.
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
    root = Path(__file__).resolve().parent.parent
    config = yaml.safe_load((root / "mkdocs.yml").read_text())
    docs = root / config["docs_dir"]
    left_out = pathspec.GitIgnoreSpec.from_lines(config["exclude_docs"].splitlines())
    pages = {p.relative_to(docs).as_posix() for p in docs.rglob("*.md")}
    pages = {p for p in pages if not left_out.match_file(p)}
    menu = set(menu_files(config["nav"]))
    for page in sorted(pages - menu):
        print(f"{config['docs_dir']}/{page} is not in the menu (nav in mkdocs.yml)")
    for page in sorted(menu - pages):
        print(f"the menu names {page}, which is no page of {config['docs_dir']}/")
    return int(pages != menu)


if __name__ == "__main__":
    sys.exit(main())
