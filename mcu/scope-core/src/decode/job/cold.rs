//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Decoder {
    /// The decoder of options `o` (its protocol) at `sample_rate`, thresholds `th` = [lane A or the
    /// input lane, lane B].
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(super) fn new(
        o: DecodeOptions,
        sample_rate: u32,
        th: [Threshold; 2],
    ) -> Result<Decoder, CfgError> {
        match o.protocol {
            Protocol::Uart => {
                Uart::new(decode::menu::config(o, sample_rate), th[0]).map(Decoder::Uart)
            }
            Protocol::I2c => Ok(Decoder::I2c(I2c::new(o, th))),
            Protocol::Spi => Ok(Decoder::Spi(Spi::new(o, th))),
            Protocol::Can => Can::new(o, sample_rate, th[0]).map(Decoder::Can),
            Protocol::Lin => Lin::new(o, sample_rate, th[0]).map(Decoder::Lin),
            Protocol::Dmx => Dmx::new(sample_rate, th[0]).map(Decoder::Dmx),
            Protocol::OneWire => OneWire::new(sample_rate, th[0]).map(Decoder::OneWire),
            Protocol::Nec => Nec::new(sample_rate, th[0]).map(Decoder::Nec),
            Protocol::Modbus => {
                let c = decode::menu::config(o, sample_rate);
                Modbus::new(c.baud, c.parity, sample_rate, th[0]).map(Decoder::Modbus)
            }
            Protocol::Ws2812 => {
                Ws2812::new(sample_rate, th[0]).map(|d| Decoder::Ws2812(d.with_led(o.led)))
            }
            Protocol::Dali => Dali::new(sample_rate, th[0]).map(Decoder::Dali),
        }
    }

    /// `feed` of DMX512, 1-Wire, NEC, Modbus, WS2812 and DALI. The marks stand here, not at
    /// the `feed_pops` of a protocol: the calls become part of this function, in the slow flash and
    /// for size. The other decoders are part of `feed`, in the fast flash.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(super) fn feed_cold(&mut self, list: &mut EntryList, pops: &[u16]) {
        match self {
            Decoder::Dmx(d) => d.feed_pops(list, pops),
            Decoder::OneWire(d) => d.feed_pops(list, pops),
            Decoder::Nec(d) => d.feed_pops(list, pops),
            Decoder::Ws2812(d) => d.feed_pops(list, pops),
            Decoder::Dali(d) => d.feed_pops(list, pops),
            Decoder::Modbus(d) => d.feed_pops(list, pops),
            // `feed` takes these
            Decoder::Uart(_)
            | Decoder::I2c(_)
            | Decoder::Spi(_)
            | Decoder::Can(_)
            | Decoder::Lin(_) => {}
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
            faults: self.list.faults(),
            next_fault: self.list.next_fault(),
            rate_milli_sps: k.rate_milli_sps(),
            offset: k.origin(),
        })
    }
}
