# docs/

The pages are listed by subject in [index.md](index.md), and on the web at https://re-owon.github.io/firmware/.

| folder | contents |
|---|---|
| `user/` | how to use the scope with this firmware |
| `developer/` | specification of each part of the firmware: what it does, the code, how it is checked |
| `reverse-engineering/` | what is known of the scope itself, and how it was found |

- Paths start at the root of the tree, the directory that holds `fpga/`, `mcu/` and `docs/`.
- `docs/46` is the page whose file name starts with 46, in any folder. The number 29 is written in full: `docs/developer/29-generator-design`.
- `docs/46` lists the register addresses. The block pages name a register and repeat no address.
- A fact about the scope stands once, in `reverse-engineering/`; other pages link to it.
- A new page gets its place in the menu, `nav` in `mkdocs.yml`; `scripts/check-docs-menu.py` finds a page without one.
