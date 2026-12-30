//! What the model does, and how well each part is known of the chip. No data sheet of this ADC is
//! public.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grade {
    /// Read from a decoded FPGA image for the board, or from firmware for it.
    Seen,
    /// Came out of a simulation of such an image.
    Simulated,
    /// Reported by others who ran one instrument; not checked here.
    Said,
    Hypothesis {
        settled_by: &'static str,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Behaviour {
    pub what: &'static str,
    pub grade: Grade,
}

const fn row(what: &'static str, grade: Grade) -> Behaviour {
    Behaviour { what, grade }
}
const fn assumed(what: &'static str, settled_by: &'static str) -> Behaviour {
    Behaviour { what, grade: Grade::Hypothesis { settled_by } }
}

pub const BEHAVIOURS: [Behaviour; 24] = [
    row(
        "a lane is one bit of the samples of one group, balls and weights as in LANES",
        Grade::Seen,
    ),
    row("the bits of a lane are samples one after another, the first sample first", Grade::Seen),
    row("a lane carries two samples per period of K3", Grade::Seen),
    assumed("the lanes change a set time after an edge of K3", "a delay sweep on an instrument"),
    assumed(
        "one sample per rising edge of J6, or per edge (parameter)",
        "the frequencies of J6 and K3 on an instrument",
    ),
    assumed("both groups sample on J6; K5 is only counted", "the traces of J6 and K5 on a board"),
    assumed(
        "with an own oscillator (parameter) the samples are not in step with the FPGA",
        "the frequency of the clock reference on the second board",
    ),
    row(
        "set-up frame: select low, 24 bits, high bit first, taken at the rising clock edge",
        Grade::Simulated,
    ),
    row("a set-up word is 8 bits of address, then 16 bits of value", Grade::Seen),
    row("each half has its own registers; T5 low selects one half, P6 low the other", Grade::Said),
    assumed(
        "the half of T5 feeds group A, the half of P6 group B",
        "the test pattern on one half of an instrument",
    ),
    row(
        "test pattern: the high byte of 0x70 for five samples, then the low byte for five",
        Grade::Said,
    ),
    row(
        "0x6C bit 2 and 0x1E bit 15 together turn the pattern on and off; one alone changes nothing",
        Grade::Said,
    ),
    row("gain words are read into coarse and fine; the samples stay as they are", Grade::Seen),
    row(
        "0x29 holds two delays; a new value without a restart sets `restart_needed`, no lane moves",
        Grade::Said,
    ),
    assumed(
        "R5 low resets all registers, and a word that ends then is lost",
        "a word sent in reset on an instrument",
    ),
    assumed("R7 or P7 high powers the chip down, the registers stay", "the data sheet"),
    assumed("in reset or power-down K3 stands still and the lanes are 0", "K3 on an instrument"),
    row(
        "clock chip frame: E7 low, 32 bits, high bit first, taken at the rising edge of D8",
        Grade::Simulated,
    ),
    row("the low three bits of a clock chip word name its register", Grade::Seen),
    assumed(
        "a clock chip frame with another number of clocks is no word",
        "a frame of 31 bits on an instrument",
    ),
    assumed(
        "no K3 before every register of the clock chip was written, in any order, once is enough; \
         then at once, without a lock time; values are not judged and later words stop nothing",
        "K3 on an instrument while the words come",
    ),
    assumed(
        "with the clock chip a sample takes 1 ns (parameter), whatever its words say",
        "`link_rate` on an instrument",
    ),
    assumed(
        "reset and power-down of the ADC leave the clock chip as it is",
        "K3 after a restart of the ADC without new clock chip words",
    ),
];
