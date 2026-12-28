#!/usr/bin/env python3
"""Host tests of fontgen.py: the committed tables, a glyph 1 pixel wide, the malformed lines.

Reads the glyph files and `src/face_tables.rs` of this tree, writes only into a temporary directory.
Takes no argument of its own (those of unittest). Exit 0 = all pass, 1 = a failure.
"""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import fontgen  # noqa: E402 (after the path of this directory)


class Fontgen(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)

    def glyph_file(self, text):
        path = os.path.join(self.dir.name, 'face.txt')
        with open(path, 'w', encoding='utf-8') as f:
            f.write(text)
        return path

    def test_the_run_of_the_readme_gives_the_committed_file(self):
        out = os.path.join(self.dir.name, 'face_tables.rs')
        subprocess.run([sys.executable, '-I', os.path.join(HERE, 'fontgen.py'), '--out', out],
                       check=True, stdout=subprocess.DEVNULL)
        with open(out, 'rb') as new, open(os.path.join(HERE, '..', 'src', 'face_tables.rs'), 'rb') as old:
            self.assertTrue(new.read() == old.read(), 'the output is not src/face_tables.rs')

    def test_an_ink_row_of_a_glyph_1_pixel_wide_is_no_comment(self):
        path = self.glyph_file('#\n# a comment\nFACE T\nU+0069 i 1\n#\n.\n#\n# <\n')
        glyph = fontgen.parse_txt(path)[0x69]
        self.assertEqual((glyph.adv, glyph.dy, glyph.h, glyph.rows), (1, -4, 4, [1, 0, 1, 1]))

    def test_a_malformed_glyph_line_is_named_by_file_and_line(self):
        for line in ['U+0048 H', 'U+', 'U+00XY H 8', 'U+0048 H eight']:
            path = self.glyph_file(f'# a comment\n{line}\n#. <\n')
            with self.subTest(line=line), self.assertRaises(SystemExit) as end:
                fontgen.parse_txt(path)
            self.assertTrue(str(end.exception.code).startswith(f'{path}:2: '), end.exception.code)


if __name__ == '__main__':
    unittest.main()
