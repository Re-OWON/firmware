//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn put_state<const M: usize>(s: &State<M>, out: &mut [u8]) {
    let mut sb = [0u8; SETUP_LEN];
    encode_setup(&s.setup, &mut sb);
    out[..SETUP_LEN].copy_from_slice(&sb);
    out[SETUP_LEN..SETUP_LEN + MEAS_LEN].copy_from_slice(&s.measures.to_le_bytes());
    let m0 = SETUP_LEN + MEAS_LEN;
    out[m0..m0 + M].copy_from_slice(&s.menu);
}

/// One stored state `b` (its length says the stored menu value count, at most M); the menu values
/// past it = `defaults`.
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn get_state<const M: usize>(b: &[u8], defaults: &[u8; M]) -> Option<State<M>> {
    let setup = decode_setup(b[..SETUP_LEN].try_into().unwrap())?;
    let measures = u16::from_le_bytes([b[SETUP_LEN], b[SETUP_LEN + 1]]);
    let mut menu = *defaults;
    let m = b.len() - SETUP_LEN - MEAS_LEN;
    menu[..m].copy_from_slice(&b[SETUP_LEN + MEAS_LEN..]);
    Some(State { setup, menu, measures })
}

/// seq of a valid copy (magic, version, stored M in `MENU_MIN..=M`, CRC, and `decode_setup` accepts
/// the setup bytes of the current state and of the used slots); None for anything else (erased,
/// torn, other version, more menu values than M). Menu values and measures are not judged: their
/// readers clamp them.
#[cfg_attr(target_os = "none", optimize(size))]
pub fn check<const M: usize>(b: &Sector) -> Option<u32> {
    if b[0..4] != MAGIC {
        return None;
    }
    let m = stored_m(b);
    if u16::from_le_bytes([b[4], b[5]]) != VERSION || !(MENU_MIN..=M).contains(&m) {
        return None;
    }
    let n = record_len(m);
    if n + 4 > CAL_AT || u32::from_le_bytes(b[n..n + 4].try_into().unwrap()) != crc32(0, &b[..n]) {
        return None;
    }
    let l = state_len(m);
    for i in 0..1 + SLOTS {
        let used = i == 0 || b[12] & (1 << (i - 1)) != 0;
        if used
            && decode_setup(b[HEADER + i * l..HEADER + i * l + SETUP_LEN].try_into().unwrap())
                .is_none()
        {
            return None;
        }
    }
    Some(u32::from_le_bytes(b[8..12].try_into().unwrap()))
}
