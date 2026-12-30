#!/usr/bin/env python3
"""Host test of package.py and, by update_file_test.py, of the update file REOWON.UPP.
 1 update_file_test.py: the layout, the way back through parse, and every refusal.
 2 The Scope.upp container: upp.py reads the literals, the CRCs and the app back; encode / decode round-trips; it is no REOWON.UPP.
 3 Each model tag has its own Scope.upp, with the version its scopes take; another tag or first number is refused.
 3b A release has a Scope.upp for no board on whose scopes the loader never ran.
 4 The vector check refuses an image whose reset vector is not inside it.
 5 The FPGA part has to be a bitstream with a trigger that fits slot A and has the id and map revision of the app.
Run: python3 -I toolchain/package/package_test.py. Last line: PACKAGE_TEST PASS."""
import os
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, '..', 'flash'))
import board_tags  # noqa: E402
import flashmap  # noqa: E402
import package  # noqa: E402
import update_file  # noqa: E402
import update_file_test  # noqa: E402
import upp  # noqa: E402



def image(n, reset):
    a = bytearray((i * 7) & 0xFF for i in range(n))
    a[0:8] = struct.pack('<II', 0x2000F000, reset)
    return bytes(a)


def refused(check, *args):
    try:
        check(*args)
    except (ValueError, AssertionError):
        return True
    return False


def check_tags(app):
    """A scope refuses a file with another tag (error 3) or another first number (error 4): its owner could not install."""
    table = board_tags.boards()
    files = {board: upp.board_packages(app, board) for board in table}
    assert {board: list(made) for board, made in files.items()} == {board: list(tags) for board, tags in table.items()}
    for board, made in files.items():
        for tag, plain in made.items():
            read = upp.parse(plain)
            assert read['crc32_ok'] and read['model'] == tag and plain[0xC8:] == app, tag
            assert read['version'] == {'parallel': 'V8.8.2', 'hds2102_ls': 'V4.7.1', 'hds2202_ls': 'V2.5.1'}[board], (tag, read['version'])
    assert files['parallel']['HDS272SE_1'] == upp.stock_package(app)
    for tag in ('HDS272SE', 'HDS2202S_1', '', None):
        assert refused(upp.stock_package, app, tag), f'stock_package accepted the tag {tag!r}'
    assert refused(upp.stock_package, app, 'HDS2102S_LS', {'hds2102_ls': {'HDS2102S_LS': 3}}), 'a V4 file for scopes that take V3'
    assert refused(upp.board_packages, app, 'hds307s'), 'board_packages accepted a board that BOARDS does not have'


def check_switch():
    """The original firmware is gone behind this update: on a board whose loader never ran, the owner may be left with a scope that does not start."""
    saved = upp.SCOPE_UPP_BOARDS, board_tags.tried_tags
    assert 'HDS272SE_1' in saved[1](), 'the run on the HDS307S is not read from rl_stock.js'
    assert upp.scope_upp_boards() == ('parallel',), 'a release holds a Scope.upp for another board than that of the HDS307S'
    try:
        board_tags.tried_tags = lambda: {'HDS272SE_1'}
        for boards in ((), ('parallel',)):
            upp.SCOPE_UPP_BOARDS = boards
            assert upp.scope_upp_boards() == boards
        for boards in (('hds2102_ls',), ('parallel', 'hds2202_ls'), ('hds307s',)):
            upp.SCOPE_UPP_BOARDS = boards
            assert refused(upp.scope_upp_boards), f'a Scope.upp for {boards}'
    finally:
        upp.SCOPE_UPP_BOARDS, board_tags.tried_tags = saved


def main():
    app = image(600, flashmap.APP_BASE + 0x201)
    length = update_file_test.check()

    scope = upp.stock_package(app)
    read = upp.parse(upp.decode(upp.encode(scope)))
    assert (read['crc32_ok'], read['version'], read['magic'], read['model']) == (True, 'V8.8.2', 'UpgradePack', 'HDS272SE_1')
    assert struct.unpack_from('<IIII', scope, upp.TABLE) == (0, 0xC8, 0, 0)
    assert struct.unpack_from('<IIII', scope, upp.TABLE + upp.ENTRY) == (1, 0xC8, len(app), zlib.crc32(app))
    assert scope[0xC8:] == app
    # the FPGA entry in front of the app is unused: the app is listed, and pack puts it back where it was
    assert read['sections'] == [{'slot': 1, 'type': 1, 'offset': 0xC8, 'size': len(app), 'crc32': zlib.crc32(app), 'crc32_ok': True}]
    with tempfile.TemporaryDirectory() as top:
        file, parts, again = (os.path.join(top, name) for name in ('Scope.upp', 'parts', 'again.upp'))
        open(file, 'wb').write(upp.encode(scope))
        for arguments in (['unpack', file, parts], ['pack', parts, again]):
            subprocess.run([sys.executable, upp.__file__, *arguments], check=True, stdout=subprocess.DEVNULL)
        assert open(os.path.join(parts, 'mcu_app.bin'), 'rb').read() == app
        assert open(again, 'rb').read() == open(file, 'rb').read()
        # A right header CRC and a wrong section CRC: unpack has to exit non-zero, a script behind it would go on with a damaged image.
        bad = bytearray(scope)
        bad[0xC8 + 3] ^= 1
        struct.pack_into('<I', bad, 0, zlib.crc32(bytes(bad[4:])))
        assert upp.parse(bytes(bad))['crc32_ok'] and not upp.parse(bytes(bad))['sections'][0]['crc32_ok']
        open(file, 'wb').write(upp.encode(bytes(bad)))
        run = subprocess.run([sys.executable, upp.__file__, 'unpack', file, os.path.join(top, 'bad')], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        assert run.returncode != 0 and b"CRC mismatch" in run.stderr, ('unpack of a wrong section CRC', run.returncode, run.stderr)
    assert refused(update_file.parse, upp.encode(scope))
    assert refused(upp.stock_package, b''), 'stock_package accepted an empty app section'
    assert refused(upp.stock_package, bytes(upp.STOCK_APP_MAX + 1)), 'stock_package accepted an app of 460,801 B'
    assert upp.stock_package(bytes(upp.STOCK_APP_MAX))[0xC8:] == bytes(upp.STOCK_APP_MAX)
    assert upp.stock_package(bytes(1))[0xC8:] == bytes(1)
    check_tags(app)
    check_switch()

    package.check_vectors(app)
    for reset in (flashmap.APP_BASE, flashmap.APP_BASE + 600 + 1, 0x08000001, flashmap.APP_BASE + 0x200):
        assert refused(package.check_vectors, image(600, reset)), f'vector check accepted reset {reset:#x}'

    bits = bytearray(b'\xFF' * 0x20 + b'\xCC\x55\xAA\x33' + bytes(0x14) + b'\xC3\0\0\x06\xD2\xB0\x4B\xB1' + bytes(300))
    package.check_fpga(update_file.Fpga(bytes(bits), 0x53C4, 0x0300), (0x53C4, 0x0300))
    for ids in ((0x53C3, 0x0300), (0x53C4, 0x0301)):
        assert refused(package.check_fpga, update_file.Fpga(bytes(bits), *ids), (0x53C4, 0x0300)), f'ids {ids}'
    factory = bits[:0x3F] + b'\xB0' + bits[0x40:]
    for bad in (bytes(factory), bytes(bits[:256]), bytes(bits) + bytes(0xC0000), bytes(400)):
        assert refused(package.check_fpga, update_file.Fpga(bad, 0x53C4, 0x0300), (0x53C4, 0x0300)), f'image of {len(bad)} B'
    print(f'PACKAGE_TEST PASS (header {update_file.HEADER} B, {length} B file)')


main()
