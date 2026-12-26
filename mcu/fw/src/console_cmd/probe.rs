//! Console domain handler: bus probes: FPGA image state, register read / write, DSET, XR (cold:
//! mcu/README.md, flash placement).
use crate::Hw;
use crate::console_cmd::dset;
use crate::pass::state::{Pending, UiState};
use console::reply::bus as reply;
use console::{Line, ProbeCmd};
use fpgamap::Bus as _;

/// Console lines of the bus probes: FPGA image state, register read / write.
#[inline(never)]
pub(super) fn console_probe(
    out: &mut Line,
    cmd: ProbeCmd,
    hw: &mut Hw,
    ui: &UiState,
    pending: &mut Pending,
) {
    match cmd {
        ProbeCmd::FpgaRead => {
            // BUNDLE read now (not the cached state of the last image load)
            let loaded = fpgamap::image::Loaded::read(&mut hw.fpga);
            let write_timing = hw.fpga.ungated().write_timing(); // SNCTL0 / SNWTCFG0 as set now
            let image_kind = ui.image.kind().map(u32::from); // of the last image load
            out.say(console::reply::screen::fpga(
                fpgamap::regs::addr::FPGA_READY,
                loaded.ready_word(),
                &image_loaded(&loaded),
                write_timing,
                image_kind,
            ));
        }
        #[cfg(feature = "debug-cmds")]
        ProbeCmd::RegRead(reg) => out.say(reply::reg(reg, hw.fpga.read_raw(reg))),
        #[cfg(feature = "debug-cmds")]
        ProbeCmd::RegWrite { register: reg, value } => {
            // on any image, past the write gate (a diagnosis command of the debug build)
            hw.fpga.ungated().write_raw(reg, value);
            out.say(reply::reg(reg, value));
        }
        // Row dset: the write data setup now (0 = the boot init value), read back
        ProbeCmd::WriteDset(d) => {
            // the timing stays in force after the reply (console measurement): no guard here, the
            // next DSET 0 / flash restores
            let (ctl, wt) = if d == 0 {
                crate::pass::image::restore_normal(&mut hw.fpga, &mut hw.dma);
                hw.fpga.ungated().write_timing()
            } else {
                dset::hold(&mut hw.fpga, &mut hw.dma, d)
            };
            out.say(reply::dset(d, ctl, wt));
        }
        // Row busread: n CPU reads alternating 0xBE / 0x06 (a test command: loop-exempt pass)
        ProbeCmd::BusReadTest(n) => {
            pending.loop_exempt = true;
            let timing = hw.fpga.ungated().write_timing();
            bus_read_test(out, hw.clock, &mut hw.fpga, timing, n);
        }
        // no parser of this build makes these (console/Cargo.toml)
        #[cfg(not(feature = "debug-cmds"))]
        ProbeCmd::RegRead(_) | ProbeCmd::RegWrite { .. } => {}
    }
}

// The loop of `XR` reloads no watchdog: its most reads stay below a tenth of the ~19 s, at 1 us a
// read (measured: 0.15 us).
const _: () = assert!(console::XR_MAX_READS <= 1_900_000, "XR longer than a tenth of the watchdog");

/// `XR <n>`: n CPU reads alternating the image ID 0xBE and the build 0x06 at the bus timing set
/// now; expected = each register's first read; reply
/// `XR n <n> wrong <w> be <hex4> b06 <hex4> us <us> bus <ctl>/<wt> [first <i> <got>]` (i = read
/// index of the first wrong read).
// cold (test path): mcu/README.md, flash placement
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
        first_image_id: expected[0],
        first_build: expected[1],
        us: clock.us_since(t0),
        ctl,
        wt,
        first,
    }));
}

/// FPGA? / RELOAD image values (BUNDLE map_rev and build are read on the v3 image id only: 0 / none
/// on any other); the text is `console::reply::screen::image_tokens` (the host decoder `_image`).
pub(crate) fn image_loaded(
    l: &fpgamap::image::Loaded,
) -> console::reply::screen::ImageLoaded<'static> {
    let fpgamap::image::ImageId { id, map_rev } = l.id_rev();
    console::reply::screen::ImageLoaded {
        id,
        map_rev,
        build: l.v3().map(|(_, build)| build),
        expect: fpgamap::image::EXPECTED,
        state: l.state().name(),
    }
}
