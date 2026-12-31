# files

The file saves of the HDS307S app to the SPI0 user drive `1:` (what every save shares, generic over
the drive and the FPGA bus) and the text of the files. Host-tested here; it knows no screen. The
module headers are short; the rules of each file kind are in the sections below.

## Modules

One line per module of `src/lib.rs`:

- `cold`: the parts that run on an event, never in every pass; `mcu/fw/memory.x` places each
  module of this name in the slow flash.
- `arb`: the arbitrary-wave file reader (ARB1.CSV..ARB8.CSV) and its table load into the FPGA.
- `arb_text`: the text of an arbitrary-wave file as numbers (`Parser`, `scaling`, `code`).
- `bode_csv`: Measure > Bode page 2 Export, BODE.CSV.
- `calib`: the saved copy of the factory calibration, SYSTEM/CALIB.BIN, written once at boot.
- `csv`: Save -> File -> Wave csv, WAVE<n>.CSV, on the `FileSave` skeleton.
- `csv_text`: the text of that file (header, rows, whole-record export).
- `decode_csv`: Measure > Decode page 2 Export, DECODE.CSV.
- `export`: the one fixed-row export path of DECODE.CSV, BODE.CSV and FFT.CSV.
- `exports`: `Exports`, the owner of the saves that a key or the console asks for.
- `fft_csv`: Measure > FFT page 3 Export, FFT.CSV.
- `log`: the data log writer, rows appended to one root file.
- `logger`: the data log of the app: row text, interval and flush policy on `log::LogWriter`.
- `name`: `FileName`, the names of the files in the root; the number is written where one is read.
- `partial`: the file of a save that ended early, and its removal.
- `refs`: reference waveforms R1 to R4 (Save -> Reference).
- `shot`: Screenshot, IMAGE<n>.BMP.

## Skeleton (lib.rs)

- `Lend`: a `fat::Disk` that lends the MSC block (fw drive.rs `Drive`: flash + port + watchdog
  kick + MSC block).
- `FileSave`: the one save skeleton: request (`begin`), the kind's own read-in steps (`Source`
  phase), then open (replace the file, full length) / free a replaced file's old chain / one
  cluster per pass / cut the file to its real length / remove a partly written file, each a lend
  refused at most `LEND_DEADLINE_MS`; every end = `Pass::End` -> `Outcome`.
- `csv::CsvIo`: Save -> File -> Wave csv on the skeleton.
- `shot::ShotIo`: Save -> File -> Image (IMAGE<n>.BMP written over, header last); not on the
  skeleton: its own phases (request / open / remove), because the capture fills every cluster and
  holds the Shot claim.
- `exports::Exports`: the owner of the saves above and of the table exports.
- `log::LogWriter`: a data log, rows appended to one root file (create / flush / stop, power-loss
  order).
- `arb::ArbLoad`: Gen > Type ARB<n>: ARB<n>.CSV read twice (count, then the table points
  streamed to the FPGA).
- `calib::CalibIo`: SYSTEM/CALIB.BIN, written once at boot.
- `refs::RefIo`: Save -> Reference (SYSTEM/NREF.BIN slots, `settings::nref`) and its Display On /
  REF? reads.

What a file shares with the screen is in `scope-core` (`file_result`, `ref_shown`,
`measure::TYPE_NAMES`, `decode::table::csv_entry`) and in `dmm::text`.

## arb

The arbitrary-wave file reader (ARB1.CSV.. ARB8.CSV in the drive's root) and its table load, a
polled job as `log::LogWriter`: each `ArbLoad::poll` reads at most ONE cluster through `Lend::lend`.
No table in RAM: pass 1 counts the values N and finds min / max, pass 2 reads the file again and
feeds the virtual table samples in order to `fpgamap::gen::Upload` (9-sample window). Integer
arithmetic only.

Text: one value per line; decimal, optional sign, fraction, exponent (`-1.5`, `+.5`, `2e-3`, `7.`);
text after the number in a field is ignored (the volts unit of crate::csv_text rows: `0,-1.23V`). A
field ends at a `,`, and at a tab or spaces before a byte that starts a number (a digit, `+`, `-`,
`.`; so `0<TAB>0.5` and `0 0.5` are two fields, `0,-1.23 V` too, but `1.5 V 2` ends in a field 2). A
line whose first field does not start with a number is skipped (headers, blank lines); of several
fields the last one that starts with a number counts.

Decimal comma, two cases. A line that holds a `;` is read as a `;`-separated one instead (a German
spreadsheet's `0;0,5`): fields end at `;`, after the first one no longer at blanks, `,` and `.` are
both the decimal point, the last field that starts with a number counts. In a file without `;` the
comma is the decimal point when it can be one in every line with a value: each `,` stands in a
column of the form `<integer>,<digits>`, maybe with an exponent (`1,22E-16`; a sign before the
integer is allowed; columns are separated by blanks before a number), and a line without `,` always
fits. So `0,5` `1` `-0,3` = 0.5, 1, -0.3 and `0<TAB>0,5` = 0.5. The one exception is an index before
the value: every line is `<integer>,<digits>` alone, without an exponent, and the integers rise by 1
from line to line, from any start. Pass 1 decides (`Commas`), pass 2 reads the same way.

Ambiguous files: decimal commas in one column whose integers happen to rise by 1 per line (`0,5`
`1,5` `2,5`) are read as index and value; an index before whole values without a sign is read as
decimal commas when it does not rise by 1 (`0,5` `10,7` `20,9`), when one line is a number without
`,` (`0,5` `1` `2,7`) or a number with an exponent (`0,5E-3` `1,7E-3`), or when blanks separate
another number before it (`0 1,5`). One line where the `,` cannot be a decimal point (`1, 0.7`,
`0,-3`, `0,5 V`, `1,5e-3 V`) makes every `,` of the file a separator.

A UTF8 byte order mark (EF BB BF) at the file start is ignored. CR LF and LF lines; the last line
may lack its end. 2..=65536 values. Mapping: virtual sample i (0..TABLE_LEN) = value
floor(i x N / TABLE_LEN), scaled min -> 0, max -> 16383 (floor). Values keep 9 significant
digits (more are cut); the scaling works in fixed point with 14 digits relative to the larger of
|min| and |max| (exact for every file whose values need fewer digits).

## bode_csv

Measure > Bode page 2 Export: the points of the finished (or stopped) sweep as BODE.CSV in the drive
root: the header line `Frequency_Hz,Gain_dB,At_most`, then one line per point (Hz with 3 decimals,
gain with 3 decimals, `<` or nothing, CRLF ended). `<` = the gain is at most Gain_dB
(`tone::Gain::AtMost`: too little on CH2); a measured gain has an empty third field, a gap point
(CH1 without the tone) an empty second and third. Every gain is written, also one outside the plot's
range.

Every point line is exactly `SHORT_ROW` bytes (right-padded with spaces before the CRLF, so a
reader's number parse trims them): the file length is known before the first cluster
(`Source::len`); the header line has no padding. The gains are read from the Trend ring
(hold::Hold::trend_points, oldest first; point k is the word k x `Sweep::cols`, every point fills
that many columns) at each cluster, 0 B of copy. A new Go during the export (the ring is rewritten), a released plot, or `crate::SAVE_DEADLINE_MS` ends the
save early (file removed, note).

## csv_text

CSV export, Save -> File -> Wave csv: the source channel as one text file, one text format (the
header `Csv::header`, rows by `Csv::row`), written front to back by one `RowCursor`; two sources of
the codes: the display window (<= WIN_MAX points in RAM, `WindowRows`; sized first with `len`) and
the whole record (depth K32 / K64, record held: 32768 / 65536 rows, read once through the FIFO by
`RecordExport`, which opens the file with an upper bound `max_len`). A picture with fewer samples
than columns gives its raw samples, never the interpolated points, and `trig_align::SPARE` more on
each side: every sample inside the picture is a row wherever the trigger alignment places the
trace. Samples outside the record are left out. A Peak-detect record gives two
rows per pair in both paths, the minimum and then the maximum, and 'Time interval' is half the
pair's time: where in its pair's time a peak was is not recorded, both rows lie in it. Layout kept
compatible with the original firmware (CRLF, nine 'label,value' header lines, blank line,
'index,CHn_Voltage(V)', one row per point); decimals 2, more below 0.01 V per code.

## decode_csv

Measure > Decode > page 2 Export: the decode event list of the held record as DECODE.CSV in the
drive root (scope_core::decode::table::CSV_HEADER, then one `csv_entry` per entry; CRLF ended here).

The list is paged by re-decode (scope_core::decode::job::DecodeJob::set_page: one job page of
MAX_ENTRIES entries at a time, 0 B of list storage), so the export writes page by page and never
holds more than the page the job has. Every entry line is exactly `ROW` bytes (the entry number is
left-padded with spaces, which a reader's number parse trims, so the Error column keeps its empty =
no fault), the header line is its text only: the file length is known before the first cluster
(FileSave::open asks `Source::len` once) without a counting pass over every page, and the clusters
(SECTOR bytes = MAX_ENTRIES rows) line up with the job pages: file line r (0 = the header) is entry
r - 1 and starts less than one row before r x `ROW`, so cluster c > 0 holds the end of entry 64c -
1, the entries 64c .. 64c + 62 and the start of entry 64c + 63. All but the first lie in job page c;
the first is the last entry of page c - 1: its line is formatted with page c - 1 and kept (`carry`,
one line) for the next cluster.

One step per main-loop pass (the FileSave skeleton: lend, replace, one cluster a pass): before each
`poll` the job's page for the cluster the skeleton writes next is asked and awaited
(`DecodeCsvIo::poll`); a changed record or other decode options (`DecodeJob::list_id` differs from
the request's), no page for `PAGE_WAIT_MS`, or `crate::SAVE_DEADLINE_MS` ends the save early (file
removed, note), as the CSV save. The list holds at most `PAGES` x MAX_ENTRIES entries; the rest of a
longer record are counted, not exported.

## fft_csv

Measure > FFT page 3 Export: the held FFT view as FFT.CSV in the drive root.

The text is made from what the screen shows and nothing else (no FFT run, no read-out claim): the
view columns of the shown trace(s) (`fft_view::Trace`, the column codes the plot draws) and the
peak table (`fft_peaks::build` of the same trace, the five peaks of the label). Layout (every line
exactly `SHORT_ROW` bytes, left-padded with spaces which a reader's number parse trims, the two
header lines without padding, CRLF ended: the length is known at the open, as DECODE.CSV):

```text
Hz,CH1 dBFS            header: one level field per shown spectrum (CH1+CH2: both shown lanes);
                       dBV / dBA with the dBV Unit
16.500,-62.3           300 rows, 250 at Zoom x1 (up to half the sample rate): the centre
                       of column c in the shown span, the level of the column; empty level = the column at the code floor
Peak,Hz,dBFS           peak table header (only with a peak)
1,10000.000,-1.2       rows 1..5, strongest first (row 1 = the exact bin frequency)
```

The level is dBFS tenths (the unit of the label's `Pk` line and the peak table in both the dB and
the Linear view unit) or, with the dBV Unit and a channel source (no volt scale on Math), dBV (dBA
for a current probe, as the label): the dBFS tenths plus the channel's
`scope_core::fft::level_offset_tenths` (the fw passes it per channel at the request, as the label adds
it); the header names the unit. A trace that changes while the file is written (a new FFT run on a
live record) ends the export "No data" (checksum of the shown columns, as DECODE.CSV ends on a
changed record); a held view never changes.

## log

Data log writer: rows of text appended to one root file of the SPI0 user drive while the scope runs.
Drive-layer part only; the menu item, the row text, the interval and the power-off hooks are the
caller's.

Life of a log (one lend of the MSC block per step, each refused at most `LEND_DEADLINE_MS`):

- `start(name)`: the next `poll` creates the file (fat `create_log`): min(largest free run,
  `LOG_BLOCKS`) blocks of 4096 bytes in contiguous clusters, the rows waiting in the first one,
  entry full length; no free cluster = end Full, nothing written.
- `push(row)`: the row waits in RAM (`PENDING` bytes at most; the only state between flushes: the
  lent block is the MSC block and cannot hold a half-filled cluster between passes).
- `poll` with rows waiting: one flush = fat `append` after a host-change re-check; the FAT and the
  directory are not written.
- `stop()`: the next `poll` flushes the rows still waiting, then fat `shrink_file` (entry length =
  bytes written, then the unused chain freed). Before the file is created: no file, end
  LogStopped.

A lend refused for `LEND_DEADLINE_MS` ends the log with end LogStopped, once; the rows waiting and
the cut follow in the first lend granted after it (`State::Cutting`). A failed re-check (the host
changed the drive over USB) or a failed write ends it with no further write: the file stays full
length.

Power-loss order (a cut between two steps); from the rows' end to the end of its block the file is
0xFF, so `logger::recover` finds the end of a full-length file at the next start. It cuts the file
after the last line end before the 0xFF: a row that a cut left without its line end goes.

- Step 1, FAT (chain allocated): cut = lost clusters only (fsck reclaims them), no file.
- Step 2, first block (header): cut = as 1.
- Step 3, directory (entry, full length): cut = a full-length file.
- Steps 4 and on, data (flushes): cut = a full-length file (the rows of the last flush done).
- Step n-1, directory (length = bytes written): cut = the chain longer than the entry (fsck truncates:
  lost clusters).
- Step n, FAT (chain cut, tail freed): clean.

Never an entry pointing at free clusters or past its chain.

## refs

Reference waveforms R1 to R4 (Save -> Reference), host-testable: the slots' state machine over a
lent drive and an FPGA bus, no hardware access of its own. Record + upload = fpgamap::refwave, the
file SYSTEM/NREF.BIN = settings::nref, the shown state = scope_core::ref_shown (`RefIo::shown`, read
by draw_screen), its FPGA-writing changes = `shown_write`.
- Display (Reference > Display): runtime only. On = load the Target slot from NREF.BIN and
  upload it into the FPGA REF RAM (`show_slot`); an empty / invalid slot leaves the bit 0, the
  menu value back to Off and the info line "R<n>: No waveform saved". Off = one ref_show write,
  no file access. Every slot Off at boot and at every FPGA image load (`image_loaded`). The menu
  value always = the mask bit of Target (`sync_menu`).
- Save: the trace of Source on the screen (TakeRunner::shown_spans, columns 0..299), with the
  setup it was taken with -> one NREF.BIN cluster, then the same recall path as Display On for
  that slot (no second upload path). The channel of Source must be on; where a spectrum stands in
  its place, the source of the spectrum instead (Math: both channels). A run in flight or without a trigger does not matter: its
  frame is not on the screen. A save waits for a finished frame on its way to the screen (the
  take-run loop does not start the next run meanwhile: `save_waiting`), at most SAVE_WAIT_MS.
- No static REF word copy: the file is the copy; a SHADOW? compare borrows the take-run arena
  for the shown slots' words (`ref_words_into_arena`).

File access only through the lent MSC block (`Lend`: no host transfer in flight). Generic over the
drive (`Lend`), the FPGA bus and the take run (`TakeRunView`) (host tests tests/refs.rs); fw
ref_io.rs passes drive::Drive, FpgaBus, the fw TakeRunner, the read-out arbiter.

## shot

Screenshot(target flash) (console SCREENSHOT FLASH, Save -> File -> Image): IMAGE<n>.BMP in the
drive root (names image1..8, kept compatible with the original firmware), filled by
fpgamap::glass::shot one cluster per main-loop pass, built in the lent MSC block (USB, keys and the
watchdog are served in between). An existing IMAGE<n>.BMP of the BMP size is written over; a new one
is created (FAT + root entry change -> msc UNIT ATTENTION). Either way a PC that has the drive open
can write no more until it ejects the drive or is replugged (`fat::SessionGuard`): over an existing
file from the first block written on (`Lend::file_rewritten`).

Write order: the block with the BMP header is zeroed first and written last (`file_block`), so a
file of new and old blocks has no header. After a power cut the drive holds: before the first write
the older picture; from then on to the last block a file no viewer opens; within the last block the
new picture, at worst without its lowest rows. A save that ends early removes a file it wrote to in
the first granted lend (`Partial::remove`: a file the host put under the name meanwhile stays),
after the outcome note; one it did not write to yet stays.
