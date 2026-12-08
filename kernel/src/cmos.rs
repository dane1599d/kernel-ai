//! The CMOS RTC at boot (plan 6.6 L-1): the wall clock read once from the
//! MC146818 through ports 0x70 and 0x71 and logged, its century from the
//! FADT's CENTURY register or, with none, the years 2000 to 2099. A FADT that
//! says the machine has no CMOS RTC is believed, and the ports left alone.
//! The `rtc` crate decodes and checks what the chip says. The reading is only
//! logged today: nothing keeps time from it yet, and kaintp is to correct the
//! clock later.

use crate::port::{inb, outb};
use crate::{hpet, log};
use rtc::{Century, Cmos, Source};

/// The index and data ports.
const INDEX: u16 = 0x70;
const DATA: u16 = 0x71;
/// With no century register, the two-digit year is taken to be 2000 to 2099.
const WINDOW: u16 = 2000;

struct Ports;

impl Cmos for Ports {
    fn read(&mut self, index: u8) -> u8 {
        // SAFETY: selecting a CMOS byte and reading it changes nothing in the
        // clock, and nothing else in the kernel uses these ports. Bit 7 of
        // the index is the NMI mask on ICH and PCH chipsets: writing it clear,
        // as here, leaves NMIs enabled (and enables them if firmware had
        // masked them), as Linux's CMOS reads do.
        unsafe {
            outb(INDEX, index & 0x7F);
            inb(DATA)
        }
    }

    fn wait_us(&mut self, us: u32) {
        let until = hpet::nanos().saturating_add(u64::from(us) * 1_000);
        while hpet::nanos() < until {
            core::hint::spin_loop();
        }
    }
}

/// Reads the clock once and logs what it says, or why it was not read.
pub fn init(platform: &acpitables::Platform) {
    if platform.no_cmos_rtc {
        log!("rtc: the FADT says this machine has no CMOS RTC; not read");
        return;
    }
    let century = Century::from_fadt(platform.rtc_century, WINDOW);
    match rtc::read(&mut Ports, century) {
        Ok(reading) => {
            let t = reading.time;
            let from = match reading.source {
                Source::Register(at) => alloc::format!("century from CMOS {at:#04x}"),
                Source::Window(first) => alloc::format!("years {first} to {}", first + 99),
                Source::EmptyRegister { at, window } => alloc::format!(
                    "century register CMOS {at:#04x} reads 0, so years {window} to {}",
                    window + 99
                ),
            };
            log!(
                "rtc: {:04}-{:02}-{:02} {:02}:{:02}:{:02} as UTC (unix {}); {}, {}-hour, {from}",
                t.year,
                t.month,
                t.day,
                t.hour,
                t.minute,
                t.second,
                reading.unix,
                if reading.binary { "binary" } else { "BCD" },
                if reading.hours_24 { 24 } else { 12 },
            );
        }
        Err(error) => log!("rtc: not read: {error}"),
    }
}
