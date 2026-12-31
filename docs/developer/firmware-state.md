# Firmware state

A value that the firmware only stores in RAM gets no console query of its own. `MEM? <hex addr> <hex len>` (`mcu/console/README.md`,
a test command) reads the bytes from the running scope; the debug info in the ELF of the same build says where a value lies and what
its bytes mean. The structs are in `mcu/fw/src/pass/state.rs`.

**Get the ELF.** Send `*IDN?`: the text after the `+` is the build id, the commit of the build. A
[release](https://github.com/Re-OWON/firmware/releases) has one ELF for each board, `reowon-<board>-app-<version>-<build id>.elf`. The board is `hds307s`
for the HDS307S, HDS272(S) and HDS242(S), `hds2102_ls` for the HDS2102(S) and HDS310S,
`hds2202_ls` for the HDS2202(S) and HDS3202S. In v0.1.2 the names are `<build id>-parallel`, `<build id>-hds2102_ls`
and `<build id>-hds2202_ls`; v0.1.1 and older have no ELF. Only the ELF of exactly this build and board fits.
Two builds of a changed tree have the same id; the length and CRC-32 in the app record (`MEM? 807cff0 10`, docs/17) tell them apart.

**Read a scope of a user elsewhere.** Ask gdb for the address and the type of the value, here a `u32` at 200072bc, and give the user the line for a
serial terminal, here `MEM? 200072bc 4`. The reply holds the bytes in the order of memory, the lowest byte of a number first.
One line reads at most 90 (hex) bytes.

    gdb -batch -ex 'set language rust' -ex 'print &hds307s_fw::pass::state::OWNERS.diag.value.value.max_pass_sw_us' ELF
