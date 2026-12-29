"""Markdown extension of the documentation pages (docs/mkdocs.yml): lists and tables are read as GitHub reads them.

GitHub lets a list or a table follow a line of text directly, a list also a table, and what belongs to a list item starts
below the text of the item. Python-Markdown wants an empty line before them and steps of four columns, and otherwise joins or
splits the blocks without a warning. This rewrites the lines while a page is built; the documents stay as they are.
"""
import re

from markdown.extensions import Extension
from markdown.preprocessors import Preprocessor

FENCE = re.compile(r"(```|~~~)")
ITEM = re.compile(r"([-*+]|\d+[.)])\s+(?=\S)")
FIRST_ITEM = re.compile(r"([-*+]|1[.)])\s+\S")              # only such an item ends a paragraph
TABLE_RULE = re.compile(r"\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$")
OTHER_BLOCK = ("#", "|", ">", "```", "~~~")                 # with ITEM: a line that cannot go on a paragraph
STEP = 4                                                    # columns per list level in Python-Markdown


class GithubBlocks(Preprocessor):
    def run(self, lines):
        out, fenced = [], False
        items = []                                           # per open list item: the column of its text
        before = ""                                          # the line before without its indent
        text = False                                         # it belongs to a paragraph outside a list
        apart = False                                        # it belongs to an item, after an empty line in that item
        for line, after in zip(lines, lines[1:] + [""]):
            line = line.expandtabs(STEP)
            body = line.lstrip()
            if not body:
                out.append("")
                before, text = "", False
                continue
            column = len(line) - len(body)
            fence, item = FENCE.match(body), None
            if not fenced:
                starts = not before or ITEM.match(body) or body.startswith(OTHER_BLOCK)
                while items and starts and column < items[-1]:
                    items.pop()
                extra = column - (items[-1] if items else 0)
                item = ITEM.match(body) if extra < STEP else None
                table = body.startswith("|") and "|" in after and TABLE_RULE.match(after)
                after_table = before.startswith("|") and item
                if after_table or item and apart or text and (table or item and FIRST_ITEM.match(body)):
                    out.append("")
                apart = bool(items) and not item and (apart or not before)
                if fence or table or item or items or body.startswith(OTHER_BLOCK) or extra > 0:
                    text = False
                elif not before or before.startswith("#"):
                    text = True
            indent = STEP * len(items)
            if not item:
                indent += max(0, column - (items[-1] if items else 0))
            out.append(" " * indent + body)
            if item:
                items.append(column + item.end())
            if fence:
                fenced = not fenced
            before = body
        return out


class GithubBlocksExtension(Extension):
    def extendMarkdown(self, md):
        md.preprocessors.register(GithubBlocks(md), "github_blocks", 28)     # after the line ends, before the fences


def makeExtension(**settings):
    return GithubBlocksExtension(**settings)
