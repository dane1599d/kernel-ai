//! A whole configuration: its AudioControl interface and its AudioStreaming
//! alt settings.

use crate::control::Control;
use crate::stream::{AltSetting, Choice, Pending, Rates, Want, pick};
use crate::walk::Walk;
use crate::{Cap, Error, MAX_ALTS, Version};
use xhci::descriptor::{ENDPOINT, INTERFACE};

const CLASS_AUDIO: u8 = 1;
const AUDIOCONTROL: u8 = 1;
const AUDIOSTREAMING: u8 = 2;
const CS_INTERFACE: u8 = 0x24;

/// What a configuration's audio function is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Device {
    pub control: Control,
    alts: [Option<AltSetting>; MAX_ALTS],
    count: usize,
    /// Alt settings of the function left out: a bad format (subslot,
    /// resolution, rates, no channels) or past [`MAX_ALTS`].
    pub skipped: u32,
    /// The steps the parse took: one per descriptor, per reference checked
    /// and per step of the loop walk.
    pub work: u32,
}

/// Whether an alt setting's error costs only that alt setting.
fn alt_only(error: Error) -> bool {
    matches!(
        error,
        Error::BadSubslot(_)
            | Error::BadResolution(_)
            | Error::BadRate(_)
            | Error::BadRange
            | Error::TooMany(Cap::Rates)
            | Error::ZeroChannels
    )
}

/// Which interfaces are the first function's streams.
#[derive(Clone, Copy)]
struct Function {
    /// The last Interface Association descriptor: first interface, count.
    association: Option<(u8, u8)>,
    /// The association's range when the AudioControl interface lies in it.
    range: Option<(u8, u8)>,
    /// A second AudioControl interface has begun another function.
    ended: bool,
}

impl Function {
    fn has(&self, control: &Control, number: u8) -> bool {
        match (control.version, self.range) {
            (Version::Uac1, _) => control.streams().contains(&number),
            (Version::Uac2, Some((first, count))) => {
                number >= first && u16::from(number) < u16::from(first) + u16::from(count)
            }
            (Version::Uac2, None) => !self.ended,
        }
    }
}

const INTERFACE_ASSOCIATION: u8 = 0x0B;

/// Which interface the walk is in. In a streaming one, the alt setting
/// being read is kept beside it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum In {
    Other,
    Control,
    Stream,
}

impl Device {
    /// Walks the configuration. The first AudioControl interface is kept,
    /// with the AudioStreaming alt settings that have a Type I PCM format and
    /// an isochronous data endpoint; alt settings of another format, and
    /// interfaces of other classes, are passed over.
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let mut device = Self {
            control: Control::empty(),
            alts: [None; MAX_ALTS],
            count: 0,
            skipped: 0,
            work: 0,
        };
        let mut header = false;
        let mut place = In::Other;
        let mut pending: Option<Pending> = None;
        // Whether the alt setting being read has had a bad format.
        let mut bad = false;
        let mut function = Function {
            association: None,
            range: None,
            ended: false,
        };
        for desc in Walk::new(bytes)? {
            let desc = desc?;
            device.work += 1;
            match desc.kind() {
                INTERFACE => {
                    let body = desc.need(9)?;
                    device.finish(pending.take(), core::mem::take(&mut bad));
                    let number = body[2];
                    place = match (body[5], body[6]) {
                        (CLASS_AUDIO, AUDIOCONTROL) if !header && body[3] == 0 => {
                            device.control.interface = number;
                            function.range = function.association.filter(|&(first, count)| {
                                number >= first
                                    && u16::from(number) < u16::from(first) + u16::from(count)
                            });
                            In::Control
                        }
                        (CLASS_AUDIO, AUDIOCONTROL) if header && body[3] == 0 => {
                            function.ended = true;
                            In::Other
                        }
                        // Alt 0 of a streaming interface has no endpoints: it
                        // is the one that frees the bus's time. Streams
                        // before the header, or of another function, are
                        // passed over.
                        (CLASS_AUDIO, AUDIOSTREAMING)
                            if header && function.has(&device.control, number) =>
                        {
                            pending = (body[3] != 0).then(|| Pending::new(number, body[3]));
                            In::Stream
                        }
                        _ => In::Other,
                    };
                }
                INTERFACE_ASSOCIATION => {
                    let body = desc.need(4)?;
                    function.association = Some((body[2], body[3]));
                }
                CS_INTERFACE => match (place, &mut pending) {
                    (In::Control, _) if !header => {
                        if desc.need(3)?[2] != 1 {
                            return Err(Error::NoControl);
                        }
                        device.control = Control::header(device.control.interface, &desc)?;
                        header = true;
                    }
                    (In::Control, _) => device.control.add(&desc)?,
                    (In::Stream, Some(alt)) if !bad => {
                        match alt.class(&desc, device.control.version) {
                            Err(error) if alt_only(error) => bad = true,
                            other => other?,
                        }
                    }
                    _ => {}
                },
                ENDPOINT => {
                    if let (In::Stream, Some(alt)) = (place, &mut pending) {
                        alt.endpoint(&desc)?;
                    }
                }
                _ => {}
            }
        }
        device.finish(pending, bad);
        if !header {
            return Err(Error::NoControl);
        }
        let mut work = device.work;
        device.control.check(&mut work)?;
        for alt in device.alts() {
            work += 1;
            device
                .control
                .get(alt.terminal)
                .ok_or(Error::Missing(alt.terminal))?;
        }
        device.work = work;
        Ok(device)
    }

    /// Keeps the alt setting just read if it is a complete one, or counts
    /// it as skipped if it is bad or there is no room for it.
    fn finish(&mut self, pending: Option<Pending>, bad: bool) {
        let Some(pending) = pending else {
            return;
        };
        match pending.done() {
            Ok(None) if !bad => {}
            Ok(Some(alt)) if !bad && self.count < MAX_ALTS => {
                self.alts[self.count] = Some(alt);
                self.count += 1;
            }
            _ => self.skipped += 1,
        }
    }

    pub fn version(&self) -> Version {
        self.control.version
    }

    pub fn alts(&self) -> impl Iterator<Item = &AltSetting> {
        self.alts[..self.count].iter().flatten()
    }

    /// The alt setting for `want`. A UAC2 alt's rates are its clock's:
    /// `clock_rates` gives the RANGE reply read from a clock source id, or
    /// None when it has not been read.
    pub fn pick(
        &self,
        want: &Want,
        clock_rates: impl Fn(u8) -> Option<Rates>,
    ) -> Result<Choice, Error> {
        let clock_for = |alt: &AltSetting| match self.control.version {
            Version::Uac1 => None,
            Version::Uac2 => self.control.clock_source(alt.terminal),
        };
        let uac2 = self.control.version == Version::Uac2;
        pick(
            self.alts().filter(|alt| !uac2 || clock_for(alt).is_some()),
            want,
            clock_for,
            clock_rates,
        )
    }
}
