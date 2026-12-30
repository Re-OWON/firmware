//! Host tests of fpgamap: image gating: scope features only on the image of this map, nothing
//! written to another map.
use super::*;

/// IMAGE_ID of the factory image (the FPGA image the unit is delivered with).
const FACTORY_ID: u16 = 0x5307;

/// Scope features only on the image of the map the fw is built from: 0xBE = 0x53C4 (interface v3
/// with the owner map) AND map_rev (0x04, [15:8] major, [7:0] minor) = the generated MAP_REV_V3 or
/// an older one down to 4.1: 4.3 is the map without the extremes rows, 4.2 the one without the
/// display word too, 4.1 the one without the level qualifier too;
/// every other image (the map before it 0x53C3 with map_rev 4-12, older layouts 0x53C2 / 0x53C1,
/// the factory image `FACTORY_ID`, its bit 13/14-swapped read, bus idle/float values) or another
/// map revision is refused (image::Loaded::state Mismatch).
/// Loaded::read reads 0x04 only on the v3 image ID.
#[test]
fn scope_image_refuses_all_but_v3_of_this_map_rev() {
    let (id, rev) = (regs::IMAGE_ID_V3, regs::MAP_REV_V3);
    assert_eq!((id, rev), (0x53C4, 0x0405));
    let kind_of = |id: u16, rev: u16, kind: u16| {
        RegFile::with((
            Answers::new(&[(FPGA_READY, 1), (IMAGE_ID, id), (MAP_REV, rev), (IMAGE_KIND, kind)]),
            Otherwise(0xDEAD),
        ))
    };
    let fpga = |id: u16, rev: u16| kind_of(id, rev, regs::image_kind::PRODUCT_WORD);
    let state = |id, rev| image::Loaded::read(&mut fpga(id, rev)).state();
    assert_eq!(state(id, rev), image::ImageState::Match);
    assert_eq!(state(id, 0x0404), image::ImageState::Match, "the map without the latch counts");
    assert_eq!(state(id, 0x0403), image::ImageState::Match, "the map without the extremes rows");
    assert_eq!(state(id, 0x0402), image::ImageState::Match, "the map without the display word");
    assert_eq!(state(id, 0x0401), image::ImageState::Match, "the map without the level qualifier");
    for kind in [0, regs::image_kind::PRODUCT_WORD + 3, 0xFFFF] {
        assert_eq!(
            image::Loaded::read(&mut kind_of(id, rev, kind)).state(),
            image::ImageState::Mismatch,
            "image kind {kind:#06x}"
        );
    }
    for old in (4..=12).chain([rev]) {
        assert_eq!(state(0x53C3, old), image::ImageState::Mismatch, "old image, map_rev {old}");
    }
    for other in [0, 12, rev + 1, 0x0400, rev + 0x100, rev - 0x100, 0xFFFF] {
        assert_eq!(state(id, other), image::ImageState::Mismatch, "map_rev {other:#06x}");
    }
    for other in [0x53C2u16, 0x53C1, FACTORY_ID, 0x3307, 0x33C4, 0x0000, 0xFFFF] {
        assert_eq!(state(other, rev), image::ImageState::Mismatch, "{other:#06x}");
    }
    let mut v3 = fpga(id, rev);
    assert_eq!(
        (image::Loaded::read(&mut v3).id_rev().map_rev, v3.ops()),
        (
            rev,
            std::vec![
                ('r', FPGA_READY),
                ('r', IMAGE_ID),
                ('r', MAP_REV),
                ('r', BUILD),
                ('r', IMAGE_KIND)
            ]
        )
    );
    for foreign in [0x53C3, FACTORY_ID] {
        let mut old = fpga(foreign, 7);
        assert_eq!(
            image::Loaded::read(&mut old).id_rev().map_rev,
            0,
            "map_rev not read on a foreign image"
        );
        assert_eq!(old.ops(), [('r', FPGA_READY), ('r', IMAGE_ID)]);
    }
}

/// The level qualifier of the edge trigger is there from map 4.2 on; an image this app does not run
/// on tells nothing.
#[test]
fn the_level_qualifier_is_in_the_image_from_map_4_2() {
    let has = |ready: u16, id: u16, rev: u16| {
        let rows = [
            (FPGA_READY, ready),
            (IMAGE_ID, id),
            (MAP_REV, rev),
            (IMAGE_KIND, regs::image_kind::PRODUCT_WORD),
        ];
        let mut bus = RegFile::with((Answers::new(&rows), Otherwise(0)));
        image::Loaded::read(&mut bus).has_level_qualifier()
    };
    let id = regs::IMAGE_ID_V3;
    assert_eq!(has(1, id, 0x0402), Some(true));
    assert_eq!(has(1, id, 0x0401), Some(false));
    for (ready, id, rev) in [
        (1, id, 0x0400),
        (1, id, 0x0502),
        (1, 0x53C3, 0x0402),
        (1, FACTORY_ID, 0x0402),
        (0, id, 0x0402),
    ] {
        assert_eq!(has(ready, id, rev), None, "ready {ready}, {id:#06x} {rev:#06x}");
    }
}

/// The write gate (`image::Gated`) behind an image that answers `id` / `rev`, after a reload from
/// the matching image: `before` ran on the matching one, the result = the writes of `after`.
fn writes_after_reload(
    id: u16,
    rev: u16,
    before: impl FnOnce(&mut image::Gated<RegFile<(Answers, Otherwise)>>),
    after: impl FnOnce(&mut image::Gated<RegFile<(Answers, Otherwise)>>),
) -> Vec<(u8, u16)> {
    let rows = Answers::new(&[
        (FPGA_READY, 1),
        (IMAGE_ID, regs::IMAGE_ID_V3),
        (MAP_REV, regs::MAP_REV_V3),
        (IMAGE_KIND, regs::image_kind::PRODUCT_WORD),
    ]);
    let mut bus = image::Gated::new(RegFile::with((rows, Otherwise(0))));
    assert!(bus.load().is_match());
    before(&mut bus);
    bus.ungated().rows.0.answer(IMAGE_ID, id);
    bus.ungated().rows.0.answer(MAP_REV, rev);
    bus.load();
    bus.ungated().clear_log();
    after(&mut bus);
    bus.ungated().writes()
}

/// The images another register map answers with: the old image ID, an older and a newer major map
/// revision.
const OTHER_MAPS: [(u16, u16); 3] = [
    (0x53C3, 12),
    (regs::IMAGE_ID_V3, regs::MAP_REV_V3 - 0x100),
    (regs::IMAGE_ID_V3, regs::MAP_REV_V3 + 0x100),
];

/// The gate over every row address: on another map only the rows of the image message and the
/// reload trigger are written; a bus that has not read an image yet is as closed; the matching
/// image gets every write.
#[test]
fn another_map_gets_only_the_rows_of_the_image_message() {
    struct All(Vec<u8>, Option<[u16; 3]>);
    impl Bus for All {
        fn write_raw(&mut self, reg: u8, _: u16) {
            self.0.push(reg);
        }
        fn read_raw(&mut self, reg: u8) -> u16 {
            let [ready, id, rev] = self.1.unwrap_or([0; 3]);
            match reg {
                FPGA_READY => ready,
                IMAGE_ID => id,
                MAP_REV => rev,
                IMAGE_KIND => regs::image_kind::PRODUCT_WORD,
                _ => 0,
            }
        }
    }
    let rows = |answer: Option<[u16; 3]>| {
        let mut bus = image::Gated::new(All(Vec::new(), answer));
        if answer.is_some() {
            bus.load();
        }
        (0..=255u8).for_each(|r| bus.write_raw(r, 1));
        core::mem::take(&mut bus.ungated().0)
    };
    let mut message = vec![OVERLAY_DATA, OVERLAY_PTR, BACKLIGHT, IMAGE_ID];
    message.extend(regs::PALETTE.iter().map(|p| p.addr()));
    message.sort_unstable();
    for (id, rev) in OTHER_MAPS {
        assert_eq!(rows(Some([1, id, rev])), message, "image {id:04X} map_rev {rev:04X}");
    }
    assert_eq!(rows(Some([0, regs::IMAGE_ID_V3, regs::MAP_REV_V3])), message, "no image answers");
    assert_eq!(rows(None), message, "before the first read");
    assert_eq!(
        rows(Some([1, regs::IMAGE_ID_V3, regs::MAP_REV_V3])).len(),
        256,
        "the matching image"
    );
}

/// The jobs that write without reading the image, on another map after a reload: the trace frame's
/// clear upload once the setup is gone, the REF layer, the acquisition start / stop / force, takes
/// and the window, the generator table, the front end's DMM row, the capture phase, the progress
/// bar and the sleep row. On the matching image each of them writes.
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at \
        this place; an alias used once only adds an indirection"
)]
fn a_running_job_writes_nothing_to_another_map() {
    use image::Gated;
    type Fpga = Gated<RegFile<(Answers, Otherwise)>>;
    let cal = scope_core::fe::Cal::parse(crate::test_record::TABLE).unwrap();
    let setup = scope_core::setup::Setup::default();
    let jobs: [(&str, &dyn Fn(&mut Fpga)); 13] = [
        ("ref upload", &|b| {
            refwave::upload(b, 0, 0, [0x8080u16; 300]);
        }),
        ("ref hide", &|b| {
            refwave::hide(b, 1, 0);
        }),
        ("ref clear", &|b| refwave::clear(b)),
        ("start", &|b| {
            start::start(b, &cal, &setup);
        }),
        ("stop", &|b| start::stop(b, &setup)),
        ("force", &|b| start::force(b)),
        ("take", &|b| window::take(b, &mut test_claim(Scan))),
        ("release", &|b| window::release(b, &mut test_claim(Scan))),
        ("rewindow", &|b| window::rewindow(b, &mut test_claim(Scan))),
        ("generator stop", &|b| gen::stop(b)),
        ("dmm aux", &|b| fe::write_dmm_aux(b, true, true)),
        ("progress", &|b| glass::display::progress(b, Some(5))),
        ("sleep", &|b| b.set(regs::SLEEP, 1)),
    ];
    // no job of a board without the stepper
    let phase: (&str, &dyn Fn(&mut Fpga)) = ("phase", &|b| phase::apply(b, 3));
    for (name, job) in jobs.into_iter().chain(regs::PHASE_STEPPER.map(|_| phase)) {
        for (id, rev) in OTHER_MAPS {
            assert_eq!(
                writes_after_reload(id, rev, |_| (), |b| job(b)),
                [],
                "{name} on {id:04X} map_rev {rev:04X}"
            );
        }
        assert!(
            !writes_after_reload(regs::IMAGE_ID_V3, regs::MAP_REV_V3, |_| (), |b| job(b))
                .is_empty(),
            "{name}: matching image"
        );
    }
    // the trace frame of the matching image, then the setup is gone
    for (id, rev) in OTHER_MAPS.into_iter().chain([(regs::IMAGE_ID_V3, regs::MAP_REV_V3)]) {
        let frame = core::cell::RefCell::new(spans::FrameUpload::new());
        let up = writes_after_reload(
            id,
            rev,
            |b| {
                frame.borrow_mut().start();
                frame.borrow_mut().finished(true);
                assert!(frame.borrow_mut().pass(b, true).uploaded);
            },
            |b| {
                frame.borrow_mut().pass(b, false);
            },
        );
        assert_eq!(
            up.is_empty(),
            id != regs::IMAGE_ID_V3 || rev != regs::MAP_REV_V3,
            "clear upload on {id:04X} map_rev {rev:04X}"
        );
    }
}
