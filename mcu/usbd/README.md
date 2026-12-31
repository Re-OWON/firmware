# usbd

The `usb-device` bus driver for the USBD block of the GD32F303 (the register block of the STM32F103
USBFS: packet RAM of 512 B, one 16-bit half-word per 32-bit word, 8 endpoint registers). Derived
from stm32-usbd 0.8.0 (MIT licence, text in `src/lib.rs`), kept as our own crate. Register and
packet-RAM access goes through the `Hardware` trait: `ChipHardware` on the chip, a register model in
the host tests (`tests/model`). `Peripheral` is the one static object per USBD block, shared by the
interrupt entry and the `UsbBus` of the `usb-device` side. The firmware and the bootloader's rescue
mode both link this crate.

## Modules

One line per module of `src/lib.rs`:

- `bus`: `UsbBus`, the `usb_device::bus::UsbBus` implementation: endpoint allocation, packet
  copies, `poll()` from the latches, reset, suspend and resume.
- `interface_endpoints`: the endpoints of each interface as the host knows them, read from the
  configuration descriptor while its packets go out on endpoint 0 (`usb-device` tells the bus no
  interface numbers); the bus uses it on SET_INTERFACE: the data toggles of that interface's
  endpoints go back to DATA0 and their halts end.
- `mmio`: the USBD block in the GD32F303 memory map, the one place of the crate with raw addresses
  (`ChipHardware`).
- `registers`: the register map, the STM32F103 USBFS layout with the GD32 names; registers are 32
  bits wide at a 4-byte step, only the low 16 bits are used.

## Tests

`tests/model` models the chip and a host driving it (endpoint registers with their write-0-to-clear
and toggle-on-1 bits, CNTR, ISTR, DADDR, BTABLE = 0, the 512 B packet RAM, the data toggles of
endpoints 1 to 7); each file of `tests/` is one behaviour: `bus_events`, `descriptors`,
`ep0_cadence`, `halt`, `held_pass`, `interrupt_in_copy`, `out_packets`, `set_interface`,
`storage_reset`, `toggle`, `withdraw`. Run from `mcu/`: `cargo test -p usbd`.

## An IN packet the host has given up

A host that gives a read up and asks again sends an OUT packet and then takes the next IN packet
some 10 us later, long before the main loop comes. For an endpoint named by
`Peripheral::withdraw_on_out` (the USBTMC bulk endpoint) the interrupt entry therefore sets STAT_TX
of a packet that still waits to NAK when an OUT packet arrives on the same number, and latches it;
the class asks `take_withdrawn` after it has read the OUT packet. `write` loads nothing there while
an OUT packet is unread. On every other endpoint the interrupt entry leaves STAT_TX alone.

## EP0 SETUP over a pending status packet

The chip behaves as follows, and the driver is built on it. When the host sends the status ZLP of a
control transfer, endpoint 0 sets CTR_RX and goes to STAT_RX NAK until software clears CTR_RX and
re-arms it. A SETUP that arrives in that state is ACKed and stored in packet RAM (COUNT0_RX = 8, the
buffer holds the SETUP, STAT_RX stays NAK), but CTR_RX and the SETUP flag are not set for it: EP0R
reads 0x6260 (CTR_RX 0, STAT_RX NAK, SETUP 0, STAT_TX NAK). Software that waits for CTR_RX never
sees that request; a driver that reads the pending ZLP later finds COUNT0_RX = 8, reports a buffer
overflow and does not re-arm, so EP0 stays dead until the next SETUP. A control request is lost this
way whenever the main loop does not poll between the status ZLP and the next SETUP (a pass of
several milliseconds).

The driver therefore clears CTR_RX of the status ZLP and re-arms EP0 in the interrupt entry
(`Peripheral::on_interrupt`), within the interrupt latency and before the next SETUP can arrive, and
only latches the event for `poll()`. A SETUP that is stored over a pending OUT packet without its
flag is still possible while a copy is running (a SETUP is accepted while STAT_RX is NAK); the bus
detects it (`read()` finds CTR_RX set after the copy and returns WouldBlock) and the interrupt entry
latches the SETUP afterwards. `Ep0Counters` (feature `debug-cmds`, console `LOOP?`) counts these
cases: status ZLPs re-armed, SETUPs latched, and OUT packets without the SETUP flag.

The host-test model (`tests/model/mod.rs`) has three treatments of such a SETUP: `Discard` (no
handshake, not stored: the host retries), `AcceptUnflagged` (the behaviour above), `AckDrop` (ACKed
and dropped, the host's IN tokens are NAKed until its 5 s timeout). The chip is `AcceptUnflagged`;
the other two stay as guards, and `ep0_cadence` runs the driver against all three. HYPOTHESIS:
CTR_RX set alone makes the SETUP unflagged and STAT_RX NAK alone does not; a capture of a SETUP that
arrives with CTR_RX clear and STAT_RX NAK and is stored unflagged would show it wrong. The tests run
both triggers (`SetupBlockedWhen`).
