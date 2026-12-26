// Derived from stm32-usbd 0.8.0 (src/registers.rs, src/pac/usb), MIT License, Copyright (c) 2018
// Matti Virkkunen.
//! GD32F303 USBD register map: the STM32F103 USBFS layout (GD32 names in brackets). Registers are
//! 32 bits wide at a 4-byte step, only the low 16 bits are used. Byte offsets from the register
//! block base.

/// USBD_EPxCS (EPxR), endpoint numbers 0..7: one register per endpoint at 4 * n.
pub const ENDPOINT_COUNT: usize = 8;
pub const fn endpoint_register(index: usize) -> usize {
    4 * index
}
/// USBD_CTL (CNTR)
pub const CONTROL: usize = 0x40;
/// USBD_INTF (ISTR)
pub const INTERRUPT_FLAGS: usize = 0x44;
/// USBD_DADDR (DADDR)
pub const DEVICE_ADDRESS: usize = 0x4C;
/// USBD_BADDR (BTABLE)
pub const BUFFER_TABLE: usize = 0x50;

// CONTROL (CNTR) bits
pub const CONTROL_FORCE_RESET: u16 = 1 << 0;
pub const CONTROL_POWER_DOWN: u16 = 1 << 1;
pub const CONTROL_LOW_POWER: u16 = 1 << 2;
pub const CONTROL_FORCE_SUSPEND: u16 = 1 << 3;
pub const CONTROL_RESET_ENABLE: u16 = 1 << 10;
pub const CONTROL_SUSPEND_ENABLE: u16 = 1 << 11;
pub const CONTROL_WAKEUP_ENABLE: u16 = 1 << 12;
pub const CONTROL_TRANSFER_ENABLE: u16 = 1 << 15;

// INTERRUPT_FLAGS (ISTR) bits. RESET/SUSP/WKUP clear on a written 0 (a written 1 keeps them); CTR
// is read-only, set while any endpoint has CTR_RX or CTR_TX.
pub const FLAG_RESET: u16 = 1 << 10;
pub const FLAG_SUSPEND: u16 = 1 << 11;
pub const FLAG_WAKEUP: u16 = 1 << 12;
pub const FLAG_TRANSFER: u16 = 1 << 15;
/// EP_ID[3:0]: the endpoint whose CTR flag the TRANSFER flag reports (read-only)
pub const FLAG_ENDPOINT_ID: u16 = 0x000F;
/// Value that clears exactly `flag` in INTERRUPT_FLAGS.
pub const fn clear_flag(flag: u16) -> u16 {
    !flag
}

// DEVICE_ADDRESS bits
pub const DEVICE_ENABLE: u16 = 1 << 7;
pub const DEVICE_ADDRESS_MASK: u16 = 0x7F;

// Endpoint register (EPxR) fields. CTR_RX/CTR_TX clear on a written 0 (written 1 = unchanged);
// DTOG_* and STAT_* flip on a written 1 (written 0 = unchanged); SETUP is read-only; EP_TYPE,
// EP_KIND and EA are plain read/write.
pub const EP_TRANSFER_RX: u16 = 1 << 15;
pub const EP_TOGGLE_RX: u16 = 1 << 14;
pub const EP_STATUS_RX_SHIFT: u32 = 12;
pub const EP_STATUS_RX: u16 = 0b11 << EP_STATUS_RX_SHIFT;
pub const EP_SETUP: u16 = 1 << 11;
pub const EP_TYPE_SHIFT: u32 = 9;
pub const EP_KIND: u16 = 1 << 8;
pub const EP_TRANSFER_TX: u16 = 1 << 7;
pub const EP_TOGGLE_TX: u16 = 1 << 6;
pub const EP_STATUS_TX_SHIFT: u32 = 4;
pub const EP_STATUS_TX: u16 = 0b11 << EP_STATUS_TX_SHIFT;
/// EP_TYPE[10:9], EP_KIND[8], EA[3:0]: written back as read.
pub const EP_TYPE_KIND_ADDRESS: u16 = 0x070F;

/// STAT_RX / STAT_TX values.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EndpointStatus {
    Disabled = 0b00,
    Stall = 0b01,
    Nak = 0b10,
    Valid = 0b11,
}

impl EndpointStatus {
    pub const fn from_bits(bits: u16) -> Self {
        match bits & 0b11 {
            0b00 => EndpointStatus::Disabled,
            0b01 => EndpointStatus::Stall,
            0b10 => EndpointStatus::Nak,
            _ => EndpointStatus::Valid,
        }
    }
}

pub const fn status_rx(epr: u16) -> EndpointStatus {
    EndpointStatus::from_bits(epr >> EP_STATUS_RX_SHIFT)
}

pub const fn status_tx(epr: u16) -> EndpointStatus {
    EndpointStatus::from_bits(epr >> EP_STATUS_TX_SHIFT)
}

/// The write value that changes nothing: hardware-set CTR bits written 1, toggle fields written 0,
/// plain fields as read (stm32-usbd `set_invariant_values`).
pub const fn epr_unchanged(epr: u16) -> u16 {
    (epr & EP_TYPE_KIND_ADDRESS) | EP_TRANSFER_RX | EP_TRANSFER_TX
}

pub const fn epr_clear_transfer_rx(epr: u16) -> u16 {
    epr_unchanged(epr) & !EP_TRANSFER_RX
}

pub const fn epr_clear_transfer_tx(epr: u16) -> u16 {
    epr_unchanged(epr) & !EP_TRANSFER_TX
}

pub const fn epr_set_status_rx(epr: u16, status: EndpointStatus) -> u16 {
    epr_unchanged(epr) | ((epr ^ ((status as u16) << EP_STATUS_RX_SHIFT)) & EP_STATUS_RX)
}

pub const fn epr_set_status_tx(epr: u16, status: EndpointStatus) -> u16 {
    epr_unchanged(epr) | ((epr ^ ((status as u16) << EP_STATUS_TX_SHIFT)) & EP_STATUS_TX)
}

// Buffer descriptor table (packet RAM, BTABLE = 0): per endpoint 4 half-words at USB-local byte
// address 8 * n.
pub const fn descriptor_address_tx(index: usize) -> usize {
    8 * index
}
pub const fn descriptor_count_tx(index: usize) -> usize {
    8 * index + 2
}
pub const fn descriptor_address_rx(index: usize) -> usize {
    8 * index + 4
}
pub const fn descriptor_count_rx(index: usize) -> usize {
    8 * index + 6
}
/// COUNTx_RX[9:0] = bytes received (BL_SIZE / NUM_BLOCK above it = buffer size).
pub const COUNT_RX_RECEIVED: u16 = 0x3FF;
