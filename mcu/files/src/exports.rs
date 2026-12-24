//! `Exports`: the saves of one file each that a key or the console asks for. The one place that
//! knows the kinds: what an idle pass, a power-off and the progress bar ask covers all of them.
use crate::{
    Lend, bode_csv::BodeCsvIo, csv::CsvIo, decode_csv::DecodeCsvIo, fft_csv::FftCsvIo, shot::ShotIo,
};

/// The saves. Request and poll are the kind's own: each reads another source.
pub struct Exports {
    /// Save > File > Image, the Shot key: IMAGE<n>.BMP.
    pub shot: ShotIo,
    /// Save > File > Wave csv: WAVE<n>.CSV.
    pub csv: CsvIo,
    /// Measure > Decode > page 2 Export: DECODE.CSV.
    pub decode_csv: DecodeCsvIo,
    /// Measure > Bode > page 2 Export: BODE.CSV.
    pub bode_csv: BodeCsvIo,
    /// Measure > FFT page 3 Export: FFT.CSV.
    pub fft_csv: FftCsvIo,
}

impl Default for Exports {
    fn default() -> Exports {
        Exports::new()
    }
}

impl Exports {
    /// Nothing runs.
    #[inline(always)] // built in the owner's static, not on the stack
    pub const fn new() -> Exports {
        Exports {
            shot: ShotIo::new(),
            csv: CsvIo::new(),
            decode_csv: DecodeCsvIo::new(),
            bode_csv: BodeCsvIo::new(),
            fft_csv: FftCsvIo::new(),
        }
    }

    /// No save runs and none has anything left to do (a failed new picture file still to remove).
    #[inline(always)] // every main-loop pass asks
    pub fn idle(&self) -> bool {
        let Exports { shot, csv, decode_csv, bode_csv, fft_csv } = self;
        shot.idle() && csv.idle() && decode_csv.idle() && bode_csv.idle() && fft_csv.idle()
    }

    /// A save of a table (DECODE.CSV, BODE.CSV, FFT.CSV) runs: it holds no read-out claim.
    #[inline(always)]
    pub fn table_busy(&self) -> bool {
        !(self.decode_csv.idle() && self.bode_csv.idle() && self.fft_csv.idle())
    }

    /// The progress bar's percent of the first running save that shows one (a picture shows none).
    #[inline(always)]
    pub fn percent(&self) -> Option<u8> {
        self.csv
            .percent()
            .or_else(|| self.decode_csv.percent())
            .or_else(|| self.bode_csv.percent())
            .or_else(|| self.fft_csv.percent())
    }

    /// The power drops or the scope restarts: no unfinished file stays.
    pub fn cut(&self, drive: &mut impl Lend) {
        let Exports { shot, csv, decode_csv, bode_csv, fft_csv } = self;
        for save in
            [csv.file_save(), decode_csv.file_save(), bode_csv.file_save(), fft_csv.file_save()]
        {
            save.cut(drive);
        }
        shot.cut(drive);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_picture_is_work_but_no_table_and_no_bar() {
        let mut e = Exports::new();
        assert_eq!((e.idle(), e.table_busy(), e.percent()), (true, false, None));
        assert!(e.shot.request(0, crate::tests::readout()));
        assert_eq!((e.idle(), e.table_busy(), e.percent()), (false, false, None));
    }
}
