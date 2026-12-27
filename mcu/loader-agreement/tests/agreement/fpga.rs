//! `ramloader::fpga_image` against `fpgamap::image`: the slots, the erase and program rules over
//! the whole chip and its edges, and the header check of an image.

use fpgamap::image as owner;
use ramloader::fpga_image as copy;

#[test]
fn fpga_flash_constants_are_those_of_the_fpga_crate() {
    assert_eq!(copy::BLOCK, owner::BLOCK);
    assert_eq!(copy::PAGE, owner::PAGE);
    assert_eq!(copy::SPI1_SIZE, owner::SPI1_SIZE);
    assert_eq!(copy::SLOT_A_END, owner::SLOT_A_END);
    assert_eq!(copy::SLOT_B, owner::SLOT_B);
    assert_eq!(copy::SLOT_B_END, owner::SLOT_B_END);
    assert_eq!(copy::HEADER_BYTES, owner::HEADER_BYTES);
}

#[test]
fn fpga_block_erase_rule_is_that_of_the_fpga_crate() {
    let end = copy::SPI1_SIZE + 2 * copy::BLOCK;
    for block in (0..=end).step_by(copy::BLOCK as usize) {
        for delta in [0, 1, 0x100, 0xFFFF, u32::MAX] {
            let address = block.wrapping_add(delta);
            assert_eq!(copy::erase_ok(address), owner::erase_ok(address), "{address:#x}");
            let address = block.wrapping_sub(delta);
            assert_eq!(copy::erase_ok(address), owner::erase_ok(address), "{address:#x}");
        }
    }
    assert!(copy::erase_ok(0) && !copy::erase_ok(0x0D_0000) && !copy::erase_ok(copy::SPI1_SIZE));
}

#[test]
fn fpga_program_rule_is_that_of_the_fpga_crate() {
    let edges = [0, copy::SLOT_A_END, 0x0D_0000, copy::SLOT_B, copy::SPI1_SIZE, u32::MAX - 1];
    let mut points: Vec<u32> = edges.into_iter().collect();
    points.extend((0..copy::SPI1_SIZE + 0x400).step_by(0x1_0000 / 4 * 3 + 0x100));
    for edge in points.clone() {
        for delta in [0, 1, 0x80, 0xFF, 0x100, 0x101, 0x1000] {
            for at in [edge.wrapping_add(delta), edge.wrapping_sub(delta)] {
                for len in [0, 1, 2, 0x7F, 0x80, 0xFF, 0x100, 0x101, 0x200, u32::MAX] {
                    assert_eq!(
                        copy::program_ok(at, len),
                        owner::program_ok(at, len),
                        "{at:#x} {len:#x}"
                    );
                }
            }
        }
    }
}

fn own_header() -> [u8; copy::HEADER_BYTES] {
    let mut head = [0x11; copy::HEADER_BYTES];
    head[0x20..0x24].copy_from_slice(&[0xCC, 0x55, 0xAA, 0x33]);
    head[0x38..0x3C].copy_from_slice(&[0xC3, 0, 0, 6]);
    head[0x3F] |= 1;
    head
}

#[test]
fn fpga_header_check_gives_the_answer_of_the_fpga_crate() {
    let good = own_header();
    assert!(copy::is_own_image(&good) && owner::is_own_image(&good));
    assert!(!copy::is_own_image(&[0xFF; copy::HEADER_BYTES]));
    assert!(!copy::is_own_image(&[0; copy::HEADER_BYTES]));
    let mut seen = [0; 2];
    for at in 0..copy::HEADER_BYTES {
        for value in 0..=255u8 {
            let mut head = good;
            head[at] = value;
            let mine = copy::is_own_image(&head);
            assert_eq!(mine, owner::is_own_image(&head), "byte {at:#x} = {value:#x}");
            seen[usize::from(mine)] += 1;
        }
    }
    assert!(seen[0] > 0 && seen[1] > 0);
}
