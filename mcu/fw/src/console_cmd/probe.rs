//! Console domain handler: bus probes: FPGA image state, DMA paths, register read / write, DSET, XR (cold: memory.x slow block by module pattern).
use crate::Hw;
use crate::console_cmd::dset;
use crate::pass::state::{Pending, UiState, UsbState};
use console::reply::bus as reply;
use console::{Action, Line, ProbeCmd};
use fpgamap::Bus as _;

/// Console lines of the bus probes: FPGA image state, DMA paths, register read / write.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
#[cfg_attr(not(feature = "debug-deep"), allow(unused_variables))] // usb: only DMA? (debug-deep) lends the sector buffer
pub(super) fn console_probe(
    out: &mut Line,
    cmd: ProbeCmd,
    hw: &mut Hw,
    ui: &UiState,
    usb: &mut UsbState,
    pending: &mut Pending,
) {
    match cmd {
        ProbeCmd::FpgaRead => {
            // BUNDLE read now (not the cached state of the last image load)
            let loaded = fpgamap::image::Loaded::read(&mut hw.fpga);
            // the EXMC write timing as set now, SNCTL0/SNWTCFG0
            // image kind of the last image load
            out.say(console::reply::screen::fpga(
                fpgamap::regs::addr::FPGA_READY,
                loaded.ready,
                &image_loaded(&loaded),
                hw.fpga.ungated().write_timing(),
                ui.image.kind.map(u32::from),
            ));
        }
        #[cfg(feature = "debug-deep")]
        ProbeCmd::DmaRead => {
            // 64 DMA reads of the design-up register 0x49 between two
            // canary words (overrun); fixed source/destination proven RAM to RAM (the FPGA ignores the
            // low address bits, so an incrementing PADDR reads the same register); first write_fixed16
            // on the shadow-only register 0x00; 1024 reads of the varying clock counter 0x92 (v3 row ut_clk_pll0ref, a page-1
            // row: only in the debug and unit images, so it reads 0 on a product image (kind 1) and `changes` is n/a there, reported as `row92 0`;
            // on a page-1 image measured 125 MHz: bits 27..12, Gray, one step per 4096 clocks = 32.8 us; the burst is ~197 us = ~6 steps),
            // burst time in DWT cycles; every change must be one Gray step (one bit).
            const CANARY: u16 = 0xC0DE;
            let mut words = [CANARY; 66];
            let r49 = hw.dma.read_register(
                &mut hw.fpga,
                fpgamap::regs::addr::FPGA_READY,
                &mut words[1..65],
            );
            let canary = words[0] == CANARY && words[65] == CANARY;
            let src = [0x1234u16, 0x5678];
            let mut got = [CANARY; 4];
            // SAFETY: `src` is a live local [u16; 2] (aligned, plain RAM, read only); `got` is a local buffer.
            let r_src = unsafe { hw.dma.read_fixed16(src.as_ptr(), &mut got[..3]) };
            let fixed_src = got[..3].iter().all(|&w| w == 0x1234) && got[3] == CANARY;
            let mut dst = [CANARY; 2];
            // SAFETY: `dst` is a live local [u16; 2] (aligned, plain RAM) that nothing else uses during the transfer;
            // all three writes land on dst[0] (fixed address), nothing beyond it.
            let r_dst = unsafe { hw.dma.write_fixed16(&[1, 2, 3], dst.as_mut_ptr()) };
            // SAFETY: the transfer has ended (write_fixed16 returned); plain RAM.
            let dst_now =
                unsafe { [core::ptr::read_volatile(&dst[0]), core::ptr::read_volatile(&dst[1])] };
            let fixed_dst = dst_now == [3, CANARY];
            // (a DMA write does not pass the bus gate: only on this fw's image)
            let r_w = if ui.image.is_match() {
                hw.dma.write_register(&mut hw.fpga, &[0, 0, 0, 0], 0x00)
            } else {
                Ok(())
            };
            // the 1024 halfwords (2 KB, over the 1 KB stack guard) land in the lent MSC block (4 KB; None while a host
            // READ/WRITE holds it, or if the block is not 2-byte aligned): then an ERR line instead of the DMA line
            let burst = usb.disk.lend(|block| {
                // SAFETY: u8 -> u16 reinterpretation of plain bytes; align_to_mut gives the aligned middle part.
                let (head, v92, _) = unsafe { block.align_to_mut::<u16>() };
                if !head.is_empty() || v92.len() < 1024 {
                    return None;
                }
                let v92 = &mut v92[..1024];
                v92.fill(0);
                let t92 = hw.clock.now_cycles();
                let r92 = hw.dma.read_register(&mut hw.fpga, 0x92, v92);
                let cyc92 = hw.clock.now_cycles().wrapping_sub(t92);
                let distinct = 1 + v92.windows(2).filter(|p| p[0] != p[1]).count();
                let gray_ok = v92.windows(2).all(|p| (p[0] ^ p[1]).count_ones() <= 1);
                Some((r92, cyc92, v92[0], v92[1023], distinct, gray_ok))
            });
            let Some(Some((r92, cyc92, v92_first, v92_last, distinct, gray_ok))) = burst else {
                return out.say(console::reply::record::err("DMA", &"no sector buffer"));
            };
            out.say(reply::dma(&reply::DmaProbe {
                ones: words[1..65].iter().filter(|&&w| w == 1).count(),
                first: words[1],
                r49_ok: r49.is_ok(),
                canary,
                fixed_src,
                src_ok: r_src.is_ok(),
                fixed_dst,
                dst_ok: r_dst.is_ok(),
                fpga_w_ok: r_w.is_ok(),
                v92_ok: r92.is_ok(),
                cycles_92: cyc92,
                v92_first,
                v92_last,
                changes: distinct - 1,
                gray: gray_ok,
                kind: ui.image.kind,
                row_92: ui.image.kind.map(|k| fpgamap::image::has_row(k, 0x92)),
            }))
        }
        #[cfg(feature = "debug-cmds")]
        ProbeCmd::RegRead(reg) => out.say(reply::reg(reg, hw.fpga.read_raw(reg))),
        #[cfg(feature = "debug-cmds")]
        ProbeCmd::RegWrite(reg, value) => {
            // on any image, past the write gate (a diagnosis command of the debug build)
            hw.fpga.ungated().write_raw(reg, value);
            out.say(reply::reg(reg, value));
        }
        // Row dset: the write data setup now (0 = the boot init value), read back
        ProbeCmd::WriteDset(d) => {
            // the timing stays in force after the reply (console measurement): no guard here, the next DSET 0 / flash restores
            let (ctl, wt) = if d == 0 {
                dset::restore_normal(&mut hw.fpga, &mut hw.dma);
                hw.fpga.ungated().write_timing()
            } else {
                dset::hold(&mut hw.fpga, &mut hw.dma, d)
            };
            out.say(reply::dset(d, ctl, wt));
        }
        // Row busread: n CPU reads alternating 0xBE / 0x06 (a test command: loop-exempt pass)
        a @ ProbeCmd::BusReadTest(n) => {
            pending.loop_exempt |= console::holds_pass(&Action::Probe(a));
            let timing = hw.fpga.ungated().write_timing();
            bus_read_test(out, hw.clock, &mut hw.fpga, timing, n);
        }
        #[cfg(not(feature = "debug-deep"))]
        _ => {} // the debug set (debug-cmds) / its deep tail (debug-deep): never parsed in this build (console/Cargo.toml)
    }
}

/// `XR <n>`: n CPU reads alternating the image ID 0xBE and the build 0x06 at the bus timing set now;
/// expected = each register's first read; reply `XR n <n> wrong <w> be <hex4> b06 <hex4> us <us> bus <ctl>/<wt>
/// [first <i> <got>]` (i = read index of the first wrong read).
// Cold (test path): own section, kept out of the fast-flash hot patterns (see fw/memory.x).
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn bus_read_test(
    out: &mut Line,
    clock: crate::clock::Clock,
    fpga: &mut impl fpgamap::Bus,
    write_timing: (u32, u32),
    n: u32,
) {
    let regs = [fpgamap::regs::IMAGE_ID, fpgamap::regs::BUILD];
    let expected = [fpga.read_row(regs[0]), fpga.read_row(regs[1])];
    let (mut wrong, mut first) = (0u32, None);
    let t0 = clock.now_cycles();
    for i in 0..n {
        let got = fpga.read_row(regs[(i & 1) as usize]);
        if got != expected[(i & 1) as usize] {
            wrong += 1;
            if first.is_none() {
                first = Some((i, got));
            }
        }
    }
    let (ctl, wt) = write_timing;
    out.say(console::reply::bus::xr(&console::reply::bus::ReadTest {
        n,
        wrong,
        be: expected[0],
        b06: expected[1],
        us: clock.us_since(t0),
        ctl,
        wt,
        first,
    }));
}

/// FPGA? / RELOAD image values (BUNDLE map_rev and build are read on the v3 image id only: 0 / none on any other);
/// the text is `console::reply::screen::image_tokens` (the host decoder `_image`).
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn image_loaded(
    l: &fpgamap::image::Loaded,
) -> console::reply::screen::ImageLoaded<'static> {
    console::reply::screen::ImageLoaded {
        id: l.id,
        map_rev: l.map_rev,
        build: l.build,
        expect: fpgamap::image::EXPECTED,
        state: l.state().name(),
    }
}
