"""Which words of a linked fw ELF the linker filled with an address, for hot_calls.py: a pointer has a
relocation there, a number that equals the address of a function has none.

The final ELF has no relocations. Pass 1 of link_cold.py links the same objects with --emit-relocs
and leaves pass1.elf, pass1.map and pass2.map in <out>.linkcold/: a site is carried from one layout
to the other by its input section (file and name) and the offset in it. Reads these files only."""
import glob
import os

import link_cold


def record_dir(elf):
    """The .linkcold directory of the link that wrote `elf`, None without one. Cargo links into
    build/<package>/<hash>/out/ and gives the ELF of the profile directory as a hard link or a
    copy: that one is known by its bytes."""
    if os.path.isdir(elf + '.linkcold'):
        return elf + '.linkcold'
    size, data = os.path.getsize(elf), None
    beside = os.path.join(glob.escape(os.path.dirname(os.path.abspath(elf))), 'build', '*', '*', 'out', '*.linkcold')
    for work in sorted(glob.glob(beside)):
        out = work[:-len('.linkcold')]
        if not os.path.isfile(out) or os.path.getsize(out) != size:
            continue
        if data is None:
            data = read(elf)
        if os.path.samefile(out, elf) or read(out) == data:
            return work
    return None


def read(path):
    with open(path, 'rb') as f:
        return f.read()


def unique(secs):
    """(file, name) -> input section, for the names that stand once in the map."""
    out = {}
    for s in secs:
        key = (s.file, s.name)
        out[key] = None if key in out else s
    return out


class LinkSites:
    """linked(address): False when the link record proves that no relocation applies to the word or
    instruction there; True also where the record cannot tell (a section without a counterpart of
    its size), so that no pointer is lost."""

    def __init__(self, elf1, map1, map2):
        self.final = link_cold.Index(link_cold.parse_map(map2)[0])
        self.first = unique(link_cold.parse_map(map1)[0])
        self.once = unique(self.final.secs)
        none = (link_cold.R_ARM_NONE, link_cold.R_ARM_V4BX)
        self.sites = {at for at, kind, _ in link_cold.Elf(elf1).relocs() if kind not in none}

    def linked(self, address):
        i = self.final.at(address)
        if i is None:
            return True
        sec = self.final.secs[i]
        key = (sec.file, sec.name)
        old = self.first.get(key)
        if self.once[key] is None or old is None or old.size != sec.size:
            return True
        return old.addr + address - sec.addr in self.sites


def linked_of(elf):
    """The `linked` function of the fw ELF `elf`; None when it has no link record (a copy of an ELF, a link that did
    not go through link_cold.py)."""
    work = record_dir(elf)
    files = [os.path.join(work, n) for n in ('pass1.elf', 'pass1.map', 'pass2.map')] if work else []
    if not files or not all(os.path.isfile(f) for f in files):
        return None
    return LinkSites(read(files[0]), read(files[1]).decode(), read(files[2]).decode()).linked
