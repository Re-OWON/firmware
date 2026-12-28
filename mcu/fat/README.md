# fat

A minimal FAT12 file layer for the SPI0 user drive `1:` (the 8 MB serial flash that the scope
exports as a USB disk); `no_std`, no allocation, no `unsafe`. Main types: `Volume` (mount, lookup,
read, create, replace, remove, in-place block rewrite), `Disk` (the sector read / write trait; the
firmware implements it on the SPI0 flash as `Drive` in `mcu/fw/src/drive.rs`), `Entry`. Users: the
crates `settings` and `files` (screenshot, CSV export, data log). The bootloader links this crate
too.

Host tests (from `mcu/`): `cargo test -p fat --target x86_64-unknown-linux-gnu`; they need
`mkfs.fat` / `fsck.fat` from dosfstools and `mcopy` from mtools.

## Modules

One line per module of `src/lib.rs`:

- `crc`: the app's one CRC32, the source file `scope-core/src/crc.rs` included by path. A
  dependency on the crate would reorder the bootloader image, which links this crate too, and the
  released bootloader stays unchanged.
- `journal`: the journal of the FAT and directory sectors and `recover` (section Journal).
- `table_guard`: `TableGuard`, `Verdict`, `TABLE_BYTES`: keeps `SYSTEM/TABLE.BIN` on a drive whose
  raw blocks a PC writes (section Table guard).
- `write`: everything that changes the drive: create, replace, remove, mkdir, append, shrink, the
  checked in-place block rewrites (`write_block_at` for the bootloader, `write_block` for the app),
  the data log calls.
- `test_support`: an in-memory disk for host tests; with the feature `test-support`
  (dev-dependencies only, never the firmware) the tests of the crates on a `Disk` use it.
- `tests`: host tests on a made-up image of the drive (`testdata/drive.rs`) and on `mkfs.fat`
  images, each checked by `fsck.fat -n` and read back with mtools. Its sub-files `tests_clusters`
  (drives as `mkfs.fat` makes them, 1 to 8 sectors per cluster), `tests_free_start` (a directory
  entry whose first cluster the FAT has free) and `tests_shared_chain` (a damaged drive on which a
  replaced file shares clusters).
- `tests_by_entry`: a file named by its entry is checked as one named by its path.
- `tests_garbage`: mount, directory walk, lookup and read on byte-mutated drive images; never a
  panic, a bounded number of reads.
- `tests_garbage_journal`: `recover` on mutated journals with the record checksum made right again.
- `tests_lfn_cut`: a power cut after every write of removing a file whose long-name entries cross
  a directory sector.
- `tests_lock`: every changing function of `Volume` refused on `SYSTEM/TABLE.BIN`.
- `tests_powercut`: a power cut at every flash operation of the metadata writes, then boot,
  `fsck.fat` and a comparison of every file. Its sub-file `tests_stale`: what the PC wrote after
  an interrupted write survives the next start.
- `tests_seqread`: a sequential read walks the FAT once per cluster.
- `tests_table_guard`: the guard on the blocks a PC tool changes, in every order.
- `test_drive`: the made-up drive image `testdata/drive.rs` (partition table, one FAT12 volume,
  `SYSTEM/TABLE.BIN`).

## Geometry

The drive is formatted as the original firmware formats it, so a host sees the same volume
(4096-byte sectors, read from SPI0 flash dumps): MBR, partition 0 at LBA 63 (0x3F000, LBA unit =
4096 B), 1985 sectors to the end of the 8 MB chip; BPB 4096 B/sector, 1 sector/cluster, 1 reserved
sector, 1 FAT of 1 sector, 512 root entries (4 sectors), 1979 data clusters, media 0xF8. A host may
reformat the drive without an MBR (superfloppy), so a boot sector at address 0 is accepted too, and
with more sectors per cluster (`mkfs.fat`'s default for this drive: 4).

Supported volumes: 4096-byte sectors, any sectors per cluster (a power of two), FAT12 with every
entry in the first FAT sector (<= 2728 clusters, covers the whole 8 MB chip). Anything else gives
`Error::Unsupported`; no write ever touches an unsupported volume.

## Scope

What the app needs: settings file, screenshots, CSV export. 8.3 names only (long-name entries are
skipped, never written), path lookup, read, create a file of N contiguous clusters, mkdir (one
cluster), in-place rewrite of one block of an existing file after a re-check (same volume, path
gives the same entry, exact chain; the host may have changed the drive over USB mass storage
meanwhile). Directories are never extended.

Callers read and write files in blocks of one sector, whatever the cluster size: the `index` of
`write_block_at` and `write_block`, the counts of `create`, `create_log` and `largest_free_run` are
such blocks.

## Power cut

Write order: FAT chain first, then cluster contents (mkdir), then the directory entry. A cut between
two sector writes leaves at worst lost clusters (`fsck` fixes them), never an entry pointing at free
clusters.

A cut inside a sector write (erase 4 KB, then program: the old content is gone first):

- FAT or directory sector on the device's layout (partition table, one partition at sector 63):
  written through the journal, `recover` ends the write at the next boot. The cost of a cut stays
  the one above.
- FAT or directory sector on any other layout (a superfloppy has no unused sectors, a second
  partition or another start may use them): no journal. A cut in the FAT write can lose every file
  longer than one cluster and all free space, a cut in a directory write the 128 entries of that
  sector.
- Data cluster (`write_block_at`, `write_block`, `append`): no journal, that cluster of that file
  is lost (the crate `settings` keeps two).
- Sectors the PC writes over USB mass storage: no journal, as on any USB stick.

`recover` ends the interrupted write only on a sector that is still broken. If the PC wrote the
sector since, or for a directory the FAT (over USB, in the app or in the bootloader's rescue mode),
or if the write had not begun, the drive stays as it is: at worst lost clusters, or a broken
directory sector the PC left broken. The same holds after a write the flash chip itself refused. How
the sector tells, and the cases it cannot: section Journal.

Data log (`create_log` / `append` / `shrink_file`, used by `files::log`): the file is created full
length over a contiguous chain, rows go in by in-place cluster rewrites only, and the stop writes
the entry (size) before the FAT (tail freed): a cut at any step leaves at worst a full-length file
or a chain longer than its entry.

## Journal

A sector write erases 4 KB first, so a power cut inside it would lose the only FAT copy or a whole
directory sector. The new content is therefore stored in the unused flash between the partition
table and the volume before the old content is erased, and `recover` (once at boot, before anything
else reads or writes the drive) repeats an interrupted write.

Layout (drive addresses): 0x1000 = the log, 256 records of 16 bytes, filled from the start without
an erase; 0x2000 to 0x3EFFF = 61 image slots of one sector, used in turn (record n: slot n % 61). A
record = four little-endian words: target address, slot, CRC32 over target + slot + image (+ FAT,
for a directory), done (all ones = the target write has not ended).

Order of one write: image slot (erase + program), record (program), target (see below), done word
(program to 0). A cut before the record is complete leaves the target untouched; after it, the last
record is not done and its image is whole. Any other done value than all ones counts as done: a
half-programmed one, and an old record whose bits a cut inside the log erase raised. The log is
erased right after its last record is done.

Rule: an open record is repeated only onto a target that our own write left broken, never onto a
whole sector. The PC writes past the log (USB mass storage of the app, or the bootloader's rescue,
where no app code runs), so an open record alone does not say that its image is the newest content.
The target itself says it:

- A target write first strikes out the head of the sector (programs zeros over the FAT's two
  reserved entries, or over name and attributes of the first directory entry), then erases and
  programs with one byte of the head left erased, and programs that byte last. So from the strike to
  the programming of that byte the head is one no PC writes (`whole`).
- Whole = the write did not begin (old content: the write is dropped, which costs what a cut
  between two writes costs), or it ended, or the PC wrote the sector since. In all three it stays
  as it is.
- A broken directory sector is repeated only while the FAT is the one it was written for (in the
  record's CRC): after a PC repaired the FAT, the old entries could point at free or foreign
  clusters.
- A PC can write the log and the slots too, so a record can name any address. Only a sector that
  the firmware writes through the journal is a target (`Volume::is_target`): the first FAT, a root
  sector, a cluster of a directory that the root holds; never the cluster of `SYSTEM/TABLE.BIN`. A
  record for another address is marked done, nothing else is written. A directory inside a
  directory is no target: no firmware code writes one (all its files lie in the root or in
  `SYSTEM`); code that does must widen `is_target` first, or a power cut there is not repaired.
- The first FAT, never another copy, decides which clusters belong to a directory. It is whole
  then: only the last record is repeated, a cut FAT write is that last record itself (its target
  needs no FAT), and the record of a directory sector counts only with the FAT it was written for
  (above). A PC can make a record for any FAT it wrote; the cluster of `TABLE.BIN` is known from
  the directory entry of the file, not from the FAT.

What the target cannot tell:

- Who made the record. A PC that breaks the head of the FAT or of a directory sector and adds a
  record for it gets its image written there: nothing judges the content of an image. While the app
  runs, `TableGuard` lets no PC break the head of a sector on the way to `SYSTEM/TABLE.BIN` (the
  same `whole`); the bootloader's rescue has no such guard.
- A cut inside the strike itself (11 bytes, 3 in the FAT) that changed only a few bits: may count
  as whole, the first entry of the sector stays damaged. The same for a cut inside the program of
  the last byte.
- The PC left a head that is no valid one while the FAT is the same as at the record: a directory
  sector emptied to zeros, a repair that kept a broken first entry, or file data in the one cluster
  of a directory it deleted. It is overwritten.
- A directory sector without an entry yet (the root's, or one inside a larger cluster) starts with
  zeros, so it counts as broken before its first write began: that write is made at boot.

Cost per metadata write: one more sector erase (plus 1/256 for the log), spread over 61 sectors.

Only on the device's drive layout: one partition, starting at sector 63 (`Volume::journaled`).
Everything else is written directly, as is a write while the log has no free record (foreign bytes
in the gap after a host partitioned the drive since boot; that write clears the log).

## Table guard

`SYSTEM/TABLE.BIN` (2156 bytes, `TABLE_BYTES`; a file of another size is not protected) is kept on a
drive whose raw blocks a PC writes. `TableGuard::check` sees each block that differs from the flash,
before it is written, and lets it pass or refuses it. It never changes the block and repairs
nothing: the caller stops every later write of the PC after the first refusal, so one refused block
never meets a later one. Verdicts depend on the block and on bytes of the flash that these rules
keep, so the order of the writes does not matter.

Refused: the file's data block; the partition table in block 0; a first byte of block 0 that brings
or takes a jump (a boot loader installed on the drive may do that: without the jump `mount` takes no
boot sector, and a bootloader that reads any jump as a boot sector finds no volume behind it); the
geometry and signature in the boot sector; a FAT block that frees the file or `SYSTEM`, ends the
file's chain or leads a chain to either; the root block and the first cluster of `SYSTEM` when the
entry they hold of `SYSTEM` or of the file changes in name, kind or cluster and size. A delete, a
rename, a move, a copy over the file and a format all change one of these. A fault of these kinds
that the first FAT of the drive has already passes: refused, it would stop every write of the PC,
and nothing would be kept by it. The PC may repair it, and cannot make it again.

Refused as well: a FAT block, or a directory block from the start of the root to the entry of
`SYSTEM` or from the start of `SYSTEM` to the entry of the file, whose head `recover` would take for
a write of our own that was cut (`journal::whole`, the one definition). The next boot would write
the image of a journal record there, and a PC can write such a record too; an empty first entry
hides the file at once. The bytes compared, and why an ordinary PC never breaks them:

- FAT, bytes 0 to 2: the media byte (F0, F8) and the ones behind it are written by a format only.
  The top two bits of byte 2 are free: the marks "in use" and "disk errors".
- Directory, first entry, byte 0: zero ends the directory, and `SYSTEM` or the file comes behind
  it; a delete writes E5. Bytes 1 to 10: a name has no character below the space.
- Byte 11: the top two attribute bits are reserved, always 0; `.` is always a directory.
- Bytes 20 and 21: the high half of the cluster, 0 on FAT12. In a part of a long name instead
  bytes 12, 26 and 27: type and cluster, always 0.

A zero as the first byte of any entry in front of the entry of `SYSTEM` (root) or of the file (first
cluster of `SYSTEM`) is refused in every block of that range: `lookup` ends at it and the file is
hidden, as by an empty first entry. 0xE5 (deleted) stays, a PC writes it on a delete.

Not guarded: the second entry a move of the file into another directory leaves on the same cluster.
Every entry of the FAT lies in the first block of each copy (`Volume::mount`).
