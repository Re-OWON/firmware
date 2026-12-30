# Firmware state

A value that the firmware only stores in RAM gets no console query of its own. `MEM? <hex addr> <hex len>` (`mcu/console/README.md`,
a test command) reads the bytes from the running scope; the debug info in the ELF of the same build says where a value lies and what
its bytes mean. `state.py` of the authors' toolchain (not published) joins the two: its map `state_paths.toml` gives each value a name.

**Get the ELF.** Send `*IDN?`: the text after the `+` is the build id, the commit of the build. The ELF of a release is the file `hds307s-fw`
in the artifact `firmware` of the workflow run `Check` that made the release. Only the ELF of exactly this build fits.
Two builds of a changed tree have the same id; the length and CRC-32 in the app record (`MEM? 807cff0 10`, docs/17) tell them apart.

**Add a value to the map.** The structs are in `mcu/fw/src/pass/state.rs`. Add a line `<key> = "<path>"` to a table of `state_paths.toml`; the
name of the value is `<table> <key>`. A path begins with a name from `[roots]`; any other path is a full gdb expression. It ends at an enum
or an `Option`, whose content exists only in the active variant. Then check all paths; a renamed field shows here:

    python3 toolchain/unit/state.py --check ELF

**Read a scope on this PC.** `DIR` holds the ELF under its build id as file name. The app record must fit the ELF, else nothing is read. No
name = the whole map. Each value is a read of its own, so two values can come from different passes of the main loop.

    python3 toolchain/unit/cli.py state --elfs DIR 'MASK? hold'

**Read a scope of a user elsewhere.** Ask gdb for the address and the type of the value, here a `u32` at 200072bc, and give the user the line for a
serial terminal, here `MEM? 200072bc 4`. The reply holds the bytes in the order of memory, the lowest byte of a number first.

    gdb -batch -ex 'set language rust' -ex 'print &hds307s_fw::pass::state::OWNERS.diag.value.value.max_pass_sw_us' ELF

One line reads at most 90 (hex) bytes. For a larger value put the replies into a file of 65536 bytes that stands for the RAM from
20000000 on, and let the map decode it:

    python3 toolchain/unit/state.py ELF IMAGE 'LOOP SWEEP? max_pass_us'
