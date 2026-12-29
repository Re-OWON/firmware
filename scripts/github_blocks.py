"""Markdown extension of the documentation pages (mkdocs.yml): a list or a table may follow a line of text directly, a list also a table.

GitHub reads it so. Python-Markdown wants an empty line between them and otherwise joins the list to the paragraph, without
a warning. This puts the empty line in while a page is built; the documents stay as they are.
"""
import re

from markdown.extensions import Extension
from markdown.preprocessors import Preprocessor

FENCE = re.compile(r"\s*(```|~~~)")
ITEM = re.compile(r"\s{0,3}([-*+]|\d+[.)])\s+\S")
FIRST_ITEM = re.compile(r"\s{0,3}([-*+]|1[.)])\s+\S")       # only such an item ends a paragraph
TABLE_RULE = re.compile(r"\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$")


class GithubBlocks(Preprocessor):
    def run(self, lines):
        out, fenced, text = [], False, False                 # text: the line before belongs to a paragraph outside a list
        for line, after in zip(lines, lines[1:] + [""]):
            if FENCE.match(line):
                fenced, text = not fenced, False
            elif not fenced:
                table = line.startswith("|") and "|" in after and TABLE_RULE.match(after)
                after_table = bool(out) and out[-1].startswith("|") and ITEM.match(line)
                if after_table or text and (table or FIRST_ITEM.match(line)):
                    out.append("")
                if table or not line.strip() or line.startswith(("#", "|", ">", " ", "\t")) or ITEM.match(line):
                    text = False
                elif not out or not out[-1].strip() or out[-1].startswith("#"):
                    text = True
            out.append(line)
        return out


class GithubBlocksExtension(Extension):
    def extendMarkdown(self, md):
        md.preprocessors.register(GithubBlocks(md), "github_blocks", 28)     # after the line ends, before the fences


def makeExtension(**settings):
    return GithubBlocksExtension(**settings)
