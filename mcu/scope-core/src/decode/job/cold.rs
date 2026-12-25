//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Decoder {
    /// The decoder of the five protocols (DMX512, 1-Wire, NEC, Modbus, WS2812): called
    /// from `new` only while one of them is selected; `th` = the input lane's threshold.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(super) fn new_cold(
        o: DecodeOptions,
        sample_rate: u32,
        th: Threshold,
    ) -> Result<Decoder, CfgError> {
        Ok(match decode::menu::protocol(o) {
            Protocol::OneWire => Decoder::OneWire(OneWire::new(sample_rate, th)?),
            Protocol::Nec => Decoder::Nec(Nec::new(sample_rate, th)?),
            Protocol::Ws2812 => Decoder::Ws2812(Ws2812::new(sample_rate, th)?),
            Protocol::Modbus => {
                let c = decode::menu::config(o, sample_rate);
                Decoder::Modbus(Modbus::new(c.baud, c.parity, sample_rate, th)?)
            }
            _ => Decoder::Dmx(Dmx::new(sample_rate, th)?),
        })
    }

    /// `feed` of the same five protocols. The marks stand here, not at the `feed_pops` of a
    /// protocol: the calls become part of this function, in the slow flash and for size. The other
    /// decoders are part of `feed`, in the fast flash.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(super) fn feed_cold(&mut self, list: &mut EntryList, pops: &[u16]) {
        match self {
            Decoder::Dmx(d) => d.feed_pops(list, pops),
            Decoder::OneWire(d) => d.feed_pops(list, pops),
            Decoder::Nec(d) => d.feed_pops(list, pops),
            Decoder::Ws2812(d) => d.feed_pops(list, pops),
            Decoder::Modbus(d) => d.feed_pops(list, pops),
            _ => {}
        }
    }
}

impl DecodeJob {
    /// Event list: show page `page` (entries page x MAX_ENTRIES ..). A different page of a done
    /// list key re-decodes the record with the kept thresholds (the next run read); false = not now
    /// (no list key, or a read in progress: ask again next pass). The fw asks each pass with the
    /// table's page.
    #[inline(never)]
    pub fn set_page(&mut self, page: u8) -> bool {
        if !self.lists() || self.state.reading() {
            return false;
        }
        if self.list.page() != Some(page) {
            self.list.clear_paged(Some(page));
            if self.has_list() {
                // the thresholds of the last read stay: the next read decodes at once
                (self.state, self.at) = (State::Waiting { refused: None }, 0);
                self.stamp = self.stamp.wrapping_add(1);
            }
        }
        true
    }

    /// The event list's page when its decode is done: None while decoding, without a list key, or
    /// with no list (a flat record or a refused config).
    #[inline(never)]
    pub fn page(&self) -> Option<Page<'_>> {
        let k = self.key.filter(|k| k.list().is_some())?;
        if !self.has_list() {
            return None;
        }
        Some(Page {
            first: self.list.first_number(),
            entries: self.list.entries(),
            total: self.list.seen(),
            rate_milli_sps: k.rate_milli_sps(),
            offset: k.origin(),
        })
    }
}
