//! Console domain handler: bus probes: FPGA image state, register read / write (cold:
//! mcu/README.md, flash placement).
use crate::Hw;
use crate::pass::state::UiState;
use console::reply::bus as reply;
use console::{Line, ProbeCmd};
use fpgamap::Bus as _;

/// Console lines of the bus probes: FPGA image state, register read / write.
#[inline(never)]
pub(super) fn console_probe(out: &mut Line, cmd: ProbeCmd, hw: &mut Hw, ui: &UiState) {
    match cmd {
        ProbeCmd::FpgaRead => {
            // the image id is read now (not the cached state of the last image load)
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
            if ui.power_cycle_needed {
                out.say(reply::power_cycle_needed());
            }
        }
        #[cfg(feature = "debug-cmds")]
        ProbeCmd::RegRead(reg) => out.say(reply::reg(reg, hw.fpga.read_raw(reg))),
        // the display takes its setup from `panel_setup` only
        #[cfg(feature = "debug-cmds")]
        ProbeCmd::RegWrite { register: reg, .. } if reg == fpgamap::regs::addr::DISPLAY_WORD => {
            out.say(reply::reg_not_written(reg));
        }
        #[cfg(feature = "debug-cmds")]
        ProbeCmd::RegWrite { register: reg, value } => {
            // on any image, past the write gate (a diagnosis command of the debug build)
            hw.fpga.ungated().write_raw(reg, value);
            out.say(reply::reg(reg, value));
        }
        // no parser of this build makes these (console/Cargo.toml)
        #[cfg(not(feature = "debug-cmds"))]
        ProbeCmd::RegRead(_) | ProbeCmd::RegWrite { .. } => {}
    }
}

/// FPGA? / RELOAD image values (map_rev and build are read on the v3 image id only: 0 / none
/// on any other); the text is `console::reply::screen::image_tokens` (the host decoder prints them
/// as text).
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
