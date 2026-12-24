//! Application layer of the fw crate: the main loop's state structs and pass functions (one module per owner) and the
//! helpers they call. Placement: `scpi_link` is cold (memory.x slow block by module pattern).
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod acq;
pub(crate) mod battery;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(
        unused_imports,
        reason = "debug-cmds off: helpers only the dropped debug handlers call"
    )
)]
pub(crate) mod boot;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod dmm;
pub(crate) mod files;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod fpga_update;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
pub(crate) mod image;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod keys;
pub(crate) mod measure;
pub(crate) mod menu_effects;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod notes;
pub(crate) mod power;
pub(crate) mod scpi_link;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(
        dead_code,
        unused_imports,
        reason = "debug-cmds off: helpers only the dropped debug handlers call"
    )
)]
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod screen;
pub(crate) mod selfcal;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod shadow;
#[cfg_attr(
    not(feature = "debug-cmds"),
    expect(dead_code, reason = "debug-cmds off: helpers only the dropped debug handlers call")
)]
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod state;
pub(crate) mod timers;
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "host test build: the pass loop and the hardware paths are not run"
    )
)]
pub(crate) mod usb_io;
