//! The enumeration bytes (device / configuration / string descriptors) must not change when the usb-device
//! string-descriptor list is trimmed to one language (mcu/vendor/usb-device). The golden bytes were recorded from
//! upstream usb-device 0.3.3 (capacity 16) before the patch; the test fails on any difference.

mod model;

use model::fw::Fw;
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};

fn get_descriptor(fw: &mut Fw, kind: u8, index: u8, lang: u16, length: u8) -> Vec<u8> {
    let packet = [0x80, 0x06, index, kind, lang as u8, (lang >> 8) as u8, length, 0];
    let acked = fw.host_setup(packet) == Handshake::Ack;
    fw.finish_control_in(packet, acked, length as usize).expect("descriptor transfer")
}

#[test]
fn enumeration_descriptors_byte_equal() {
    let v = Variant { setup: SetupWhileRxPending::Discard, blocked_when: SetupBlockedWhen::RxPending };
    let (peripheral, bus) = model::fw::allocator(v);
    let mut fw = Fw::build_three_strings(peripheral, bus);
    fw.bus_reset();

    let device = get_descriptor(&mut fw, 1, 0, 0, 18);
    let config = get_descriptor(&mut fw, 2, 0, 0, 255);
    let lang = get_descriptor(&mut fw, 3, 0, 0, 255);
    let manufacturer = get_descriptor(&mut fw, 3, 1, 0x0409, 255);
    let product = get_descriptor(&mut fw, 3, 2, 0x0409, 255);
    let serial = get_descriptor(&mut fw, 3, 3, 0x0409, 255);
    assert_eq!(device, [18, 1, 16, 2, 239, 2, 1, 8, 69, 83, 52, 18, 16, 0, 1, 2, 3, 1], "device descriptor");
    assert_eq!(config, [9, 2, 9, 0, 0, 1, 0, 128, 50], "configuration descriptor");
    assert_eq!(lang, [4, 3, 9, 4], "string 0 (language list)");
    assert_eq!(manufacturer, utf16_descriptor("owonre"), "string 1");
    assert_eq!(product, utf16_descriptor("HDS307S newmcu rescue"), "string 2");
    assert_eq!(serial, utf16_descriptor("SN0001"), "string 3");
}

fn utf16_descriptor(text: &str) -> Vec<u8> {
    let mut d = vec![0, 3];
    for unit in text.encode_utf16() {
        d.extend_from_slice(&unit.to_le_bytes());
    }
    d[0] = d.len() as u8;
    d
}
