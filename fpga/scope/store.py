# Sample store (spec docs/developer/47-record-contract.md, interface docs/developer/31-interfaces.md): 16 BRAM32K
# (4 rows x 4 columns of 4096 x 8), byte address b: column = b[1:0], row = b[15:14], RAM address =
# b[13:2]. One write port (recorder, registered twice before the RAMs), one read port per reader
# (iface.READERS), time-multiplexed (reader n served when the turn counter is n). Clock domain:
# core. Read data leaves each RAM through the RAM's own output register (BRAM32K OUTREG = stage T3
# of the read pipeline, see below). Verification: in the benches of its readers,
# fpga/scope/verify/prefetch/, readout/ and xy/, which connect the store to the block.
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from .iface import N_READERS, READERS, STORE_ADDR_BITS, STORE_READ_LAT, StoreRead, StoreWrite
from common.eg4 import bram32k_x8_outreg
from .noreset import read_under

ROWS, COLS = 4, 4
# raddr -> dob: the RAM and its output register (eg4.bram32k_x8_outreg)
RAM_LAT = 2


class Store(wiring.Component):
    def __init__(self):
        super().__init__({
            "wr": In(StoreWrite),
            **{f"rd_{n}": In(StoreRead) for n in READERS},
        })

    def elaborate(self, platform):
        m = Module()
        # Reset (rule: docs/43): the write enables, the turn counter and the reader id of each read
        # stage have it; addresses and data are read only under them and have none
        # ---- write: stage 1 = the port registered, stage 2 = per column enable/address/byte ------
        we1, wide1 = Signal(name="we1"), Signal(name="wide1", reset_less=True)
        addr1, data1 = Signal(STORE_ADDR_BITS, name="addr1", reset_less=True), Signal(32, name="data1", reset_less=True)
        read_under(we1, wide1, addr1, data1)
        m.d.sync += [we1.eq(self.wr.we), addr1.eq(self.wr.addr), data1.eq(self.wr.data), wide1.eq(self.wr.wide)]
        col_we = [[Signal(name=f"we_r{r}c{c}") for c in range(COLS)] for r in range(ROWS)]
        col_addr = [Signal(12, name=f"waddr_c{c}", reset_less=True) for c in range(COLS)]
        col_data = [Signal(8, name=f"wdata_c{c}", reset_less=True) for c in range(COLS)]
        for c in range(COLS):
            read_under(Cat(col_we[r][c] for r in range(ROWS)), col_addr[c], col_data[c])
        for c in range(COLS):
            # wide (PEAK, addr[1:0] = 0): lane c -> column c; narrow (addr[0] = 0): lanes 0/1 ->
            # columns addr[1]*2 + 0/1
            lane = Mux(wide1, c, c & 1)
            hit = wide1 | (addr1[1] == (c >> 1))
            m.d.sync += [col_addr[c].eq(addr1[2:14]), col_data[c].eq(data1.word_select(lane, 8))]
            for r in range(ROWS):
                m.d.sync += col_we[r][c].eq(we1 & hit & (addr1[14:16] == r))

        # ---- read ------------------------------------------------------------------------------
        # turn counter -> T0 request accepted -> T1 address registered -> T2 RAM read latch -> T3
        # the RAM's output register (BRAM32K OUTREG: the long route to the row mux starts at a
        # register) -> T4 = STORE_READ_LAT row mux registered = rvalid / rdata.
        readers = [getattr(self, f"rd_{n}") for n in READERS]
        turn = Signal(range(N_READERS))
        m.d.sync += turn.eq(Mux(turn == N_READERS - 1, 0, turn + 1))
        for n, p in enumerate(readers):
            m.d.comb += p.ready.eq(turn == n)
        raddr = Signal(12, reset_less=True)
        # one-hot reader per stage
        rid = [Signal(N_READERS, name=f"rid{k}") for k in range(STORE_READ_LAT)]
        # the RAM row, up to the stage that selects rdata
        rrow_d = [Signal(2, name=f"rrow{k}", reset_less=True) for k in range(RAM_LAT + 1)]
        read_under(rid[0], raddr)
        for k in range(RAM_LAT + 1):
            read_under(rid[k], rrow_d[k])
        sel_addr = Array(p.addr for p in readers)[turn]
        m.d.sync += [raddr.eq(sel_addr[2:14]),
                     rid[0].eq(Cat(*[p.valid & p.ready for p in readers])), rrow_d[0].eq(sel_addr[14:16])]
        for k in range(1, STORE_READ_LAT):
            m.d.sync += rid[k].eq(rid[k - 1])
        for k in range(1, RAM_LAT + 1):
            m.d.sync += rrow_d[k].eq(rrow_d[k - 1])
        # the 16 RAMs: T2 + T3 inside each (eg4.bram32k_x8_outreg); dob = the word of raddr two
        # clocks after T1
        dob = [[bram32k_x8_outreg(m, f"ram_r{r}c{c}", col_addr[c], col_data[c], col_we[r][c], raddr)
                for c in range(COLS)] for r in range(ROWS)]
        rdata = Signal(32, reset_less=True)
        read_under(rid[-1], rdata)
        # stage k of rid / rrow_d belongs to the address that was in raddr k clocks ago; rdata is
        # one register behind dob
        assert STORE_READ_LAT == 1 + RAM_LAT + 1
        m.d.sync += rdata.eq(Array(Cat(*dob[r]) for r in range(ROWS))[rrow_d[RAM_LAT]])
        for n, p in enumerate(readers):
            m.d.comb += [p.rvalid.eq(rid[STORE_READ_LAT - 1][n]), p.rdata.eq(rdata)]
        return m
