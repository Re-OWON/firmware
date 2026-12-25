//! The console reply lines onto the CDC queue, and the mark of a line that did not fit (FWA-39).
use crate::cdc_tx::TxQueue;

/// One console reply line onto the CDC queue (empty = no reply). A line that does not fit is
/// dropped whole and leaves a mark: the next reply is led by `ERR reply lost`, so a host that sent
/// many lines without reading sees where its answers stop.
#[inline(never)]
pub(crate) fn queue_reply(tx: &mut TxQueue, line: &[u8]) {
    if line.is_empty() {
        return;
    }
    let mark: &[u8] = if tx.lost { console::lit!(b"ERR reply lost\r\n") } else { b"" };
    tx.lost = tx.push(mark).and_then(|()| tx.push(line)).is_err();
}
