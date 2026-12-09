//! Jack detection (plan 6 M-4; ADR 0007's HD Audio row): which headphone
//! jacks have something plugged in, and the sound moved to match. Plugged
//! headphones get their pin driven, headphone amplifier on and EAPD on, and
//! the speakers go quiet (pin off, EAPD off); unplugged, the other way round.
//! Only those bits change: the rest of each pin's control (In Enable, VRef)
//! and of its EAPD/BTL byte (BTL, L/R swap) stay as the pin had them.
//!
//! A pin is sensed when it is a headphone jack (its configuration default's
//! port is a jack, not a fixed device or nothing) whose caps say presence
//! detect, whose board does not override it, and which reaches the DAC the
//! stream plays on; its path to that DAC is opened when the jacks are set up
//! ([`Controller::jacks`]). One that can send unsolicited responses gets a
//! tag of its own (SET_UNSOLICITED_ENABLE), and the controller passes them on
//! (GCTL.UNSOL); every sensed pin is also read on each round of service, so
//! one that sends none is polled.
//!
//! A read is GET_PIN_SENSE's presence bit, after a sense measurement when the
//! pin requires one. Presence changes only when two reads, a round apart,
//! agree on it (the debounce): a plug's contacts that bounce, or a codec that
//! flaps, change nothing until a read is confirmed. A pin is read once a
//! round at most: further responses for it that round are coalesced. An
//! unsolicited response with a tag no pin was given, from another codec, or
//! a solicited one out of turn, is counted and passed over. At most
//! [`MAX_PINS`] pins are kept, sensed headphone pins before the rest; the
//! others are counted in [`Jacks::skipped`]. Nothing here allocates.

use devkit::Host;

use crate::controller::{Controller, Regs};
use crate::graph::{self, Codec, FunctionGroup};
use crate::verb::{
    self, Config, Device, EAPD, Kind, PIN_HP_ENABLE, PIN_OUT_ENABLE, PIN_SENSE_PRESENT, PinCaps,
    Port, Response, Verb, WidgetCaps, param,
};
use crate::{Error, Opened};

/// The most headphone and speaker pins kept from one codec.
pub const MAX_PINS: usize = 8;
const SETUP_OVER: &str = "over 4096 commands setting up the jacks";
const ROUND_OVER: &str = "over 4096 commands in one round of jack service";

/// What a kept pin is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Headphones,
    Speaker,
}

/// Where the sound goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Headphones are plugged in: they play, the speakers do not.
    Headphones,
    /// None are: the speakers play.
    Speakers,
}

/// What an unsolicited response did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The pin `nid` was read; `route` is where the sound moved, if it did.
    Sensed { nid: u8, route: Option<Route> },
    /// For the pin `nid`, already read this round.
    Coalesced(u8),
    /// A solicited response, here out of turn.
    Solicited,
    /// From a codec other than the one the jacks are on.
    OtherCodec(u8),
    /// A tag no pin was given.
    UnownedTag(u8),
}

/// A headphone or speaker pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    pub nid: u8,
    pub role: Role,
    pub caps: PinCaps,
    /// Its output amplifier's 0 dB step, when it has an amplifier.
    pub gain: Option<u8>,
    /// Presence is read from it.
    pub sensed: bool,
    /// The tag its unsolicited responses carry; 0 when it sends none.
    pub tag: u8,
    /// Something is plugged in, as last confirmed.
    pub present: bool,
    /// Its widget can send unsolicited responses.
    unsolicited: bool,
    /// Its pin control and EAPD/BTL as found, whose other bits are kept.
    control: u8,
    eapd: u8,
    /// The last read, which the next must agree with to change `present`.
    last: Option<bool>,
    /// Read this round.
    fresh: bool,
}

/// Unsolicited responses passed over, by why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ignored {
    pub solicited: u32,
    pub other_codec: u32,
    pub unowned_tag: u32,
    /// For a pin already read that round.
    pub coalesced: u32,
}

/// One codec's headphone and speaker pins and where the sound goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jacks {
    pins: [Pin; MAX_PINS],
    len: usize,
    /// The codec address the pins are on.
    codec: u8,
    /// Headphone and speaker pins past [`MAX_PINS`], not kept.
    pub skipped: u16,
    /// Headphone jacks not sensed because they do not reach the stream's DAC.
    pub unreachable: u16,
    pub ignored: Ignored,
    /// Where the sound was last sent; None before [`Jacks::start`].
    route: Option<Route>,
}

impl Jacks {
    pub fn pins(&self) -> &[Pin] {
        &self.pins[..self.len]
    }

    pub fn route(&self) -> Option<Route> {
        self.route
    }

    /// Whether anything switches: at least one headphone pin is sensed.
    /// Without one the pins are left as the bring-up set them.
    pub fn switches(&self) -> bool {
        self.pins()
            .iter()
            .any(|p| p.role == Role::Headphones && p.sensed)
    }

    /// Turns on each tagged pin's unsolicited responses, reads each sensed
    /// pin once, and sends the sound to the speakers: that read is confirmed
    /// (or not) by the first round's, like any other. Returns the route, or
    /// None when nothing switches.
    pub fn start(&mut self, codec: &mut dyn Codec) -> Result<Option<Route>, Error> {
        for pin in self.pins[..self.len].iter_mut().filter(|p| p.sensed) {
            if pin.tag != 0 {
                codec.verb(pin.nid, Verb::set_unsolicited_enable(pin.tag))?;
            }
            pin.present = false;
            pin.last = Some(read(codec, pin)?);
        }
        self.route = None;
        self.switch(codec)
    }

    /// Handles one unsolicited response: reads the pin it is for, unless it
    /// was read this round, and moves the sound if a change is confirmed.
    pub fn event(&mut self, codec: &mut dyn Codec, response: Response) -> Result<Event, Error> {
        if !response.unsolicited {
            self.ignored.solicited = self.ignored.solicited.saturating_add(1);
            return Ok(Event::Solicited);
        }
        if response.codec != self.codec {
            self.ignored.other_codec = self.ignored.other_codec.saturating_add(1);
            return Ok(Event::OtherCodec(response.codec));
        }
        let tag = response.tag();
        let found = self.pins[..self.len]
            .iter_mut()
            .find(|p| p.sensed && p.tag != 0 && p.tag == tag);
        let Some(pin) = found else {
            self.ignored.unowned_tag = self.ignored.unowned_tag.saturating_add(1);
            return Ok(Event::UnownedTag(tag));
        };
        let nid = pin.nid;
        if pin.fresh {
            self.ignored.coalesced = self.ignored.coalesced.saturating_add(1);
            return Ok(Event::Coalesced(nid));
        }
        observe(codec, pin)?;
        let route = self.switch(codec)?;
        Ok(Event::Sensed { nid, route })
    }

    /// Reads every sensed pin not read this round, moves the sound if a
    /// change is confirmed, and ends the round. Returns where it moved.
    pub fn poll(&mut self, codec: &mut dyn Codec) -> Result<Option<Route>, Error> {
        let polled = self.poll_unread(codec);
        self.end_round();
        polled
    }

    fn poll_unread(&mut self, codec: &mut dyn Codec) -> Result<Option<Route>, Error> {
        for pin in self.pins[..self.len].iter_mut().filter(|p| p.sensed) {
            if !pin.fresh {
                observe(codec, pin)?;
            }
        }
        self.switch(codec)
    }

    /// Ends a round, read or not: each pin may be read again.
    pub fn end_round(&mut self) {
        for pin in self.pins[..self.len].iter_mut() {
            pin.fresh = false;
        }
    }

    /// Sends the sound where the confirmed presences say, if that is not
    /// where it already goes.
    fn switch(&mut self, codec: &mut dyn Codec) -> Result<Option<Route>, Error> {
        if !self.switches() {
            return Ok(None);
        }
        let plugged = self
            .pins()
            .iter()
            .any(|p| p.role == Role::Headphones && p.sensed && p.present);
        let route = match plugged {
            true => Route::Headphones,
            false => Route::Speakers,
        };
        if self.route == Some(route) {
            return Ok(None);
        }
        for pin in self.pins() {
            let on = match pin.role {
                // A headphone pin that is not sensed is left alone.
                Role::Headphones if !pin.sensed => continue,
                Role::Headphones => route == Route::Headphones,
                Role::Speaker => route == Route::Speakers,
            };
            drive(codec, pin, on)?;
        }
        self.route = Some(route);
        Ok(Some(route))
    }

    /// Gives each sensed pin that can send unsolicited responses its tag,
    /// 1 to [`MAX_PINS`], by its place; the rest get none.
    fn tag(&mut self) {
        for (i, pin) in self.pins[..self.len].iter_mut().enumerate() {
            pin.tag = match pin.sensed && pin.unsolicited {
                true => (i + 1) as u8,
                false => 0,
            };
        }
    }

    /// Keeps `pin`: in a free place, else in place of the last pin not
    /// sensed when `pin` is sensed; else counts it skipped.
    fn keep(&mut self, pin: Pin) {
        if self.len < MAX_PINS {
            self.pins[self.len] = pin;
            self.len += 1;
            return;
        }
        self.skipped = self.skipped.saturating_add(1);
        if pin.sensed
            && let Some(slot) = self.pins.iter_mut().rev().find(|p| !p.sensed)
        {
            *slot = pin;
        }
    }
}

/// One pin on or off: its pin control's output and headphone-amplifier bits
/// (the latter for a headphone pin that has one), its output amplifier's
/// mute, and EAPD; their other bits as found.
fn drive(codec: &mut dyn Codec, pin: &Pin, on: bool) -> Result<(), Error> {
    let hp = match pin.role == Role::Headphones && pin.caps.headphone() {
        true => PIN_HP_ENABLE,
        false => 0,
    };
    let kept = pin.control & !(PIN_OUT_ENABLE | PIN_HP_ENABLE);
    let control = kept | if on { PIN_OUT_ENABLE | hp } else { 0 };
    codec.verb(pin.nid, Verb::set_pin_control(control))?;
    if let Some(gain) = pin.gain {
        codec.verb(pin.nid, Verb::set_amp(true, 0, !on, gain))?;
    }
    if pin.caps.eapd() {
        let eapd = (pin.eapd & !EAPD) | if on { EAPD } else { 0 };
        codec.verb(pin.nid, Verb::set_eapd(eapd))?;
    }
    Ok(())
}

/// One presence read: a sense measurement first when the pin needs one.
fn read(codec: &mut dyn Codec, pin: &Pin) -> Result<bool, Error> {
    if pin.caps.trigger_required() {
        codec.verb(pin.nid, Verb::execute_pin_sense())?;
    }
    Ok(codec.verb(pin.nid, Verb::get_pin_sense())? & PIN_SENSE_PRESENT != 0)
}

/// Reads `pin` for this round, and changes its presence when this read and
/// the last agree on something new.
fn observe(codec: &mut dyn Codec, pin: &mut Pin) -> Result<(), Error> {
    let now = read(codec, pin)?;
    if pin.last == Some(now) {
        pin.present = now;
    }
    pin.last = Some(now);
    pin.fresh = true;
    Ok(())
}

/// The headphone and speaker pins among `group`'s widgets on the codec at
/// `address`: analogue, output-capable, wired to something. A headphone jack
/// with presence detect is sensed, and tagged if it can send unsolicited
/// responses. Nothing is sent to the pins yet ([`Jacks::start`]), and
/// whether a sensed pin reaches the stream's DAC is [`Controller::jacks`]'s
/// to check.
pub fn find(codec: &mut dyn Codec, group: &FunctionGroup, address: u8) -> Result<Jacks, Error> {
    let blank = Pin {
        nid: 0,
        role: Role::Speaker,
        caps: PinCaps(0),
        gain: None,
        sensed: false,
        tag: 0,
        present: false,
        unsolicited: false,
        control: 0,
        eapd: 0,
        last: None,
        fresh: false,
    };
    let mut jacks = Jacks {
        pins: [blank; MAX_PINS],
        len: 0,
        codec: address,
        skipped: 0,
        unreachable: 0,
        ignored: Ignored::default(),
        route: None,
    };
    let mut group_amp = None;
    for nid in group.first..group.first.saturating_add(group.count) {
        let caps = WidgetCaps(codec.verb(nid, Verb::get_parameter(param::AUDIO_WIDGET_CAP))?);
        if caps.kind() != Kind::Pin || caps.digital() {
            continue;
        }
        let pin_caps = PinCaps(codec.verb(nid, Verb::get_parameter(param::PIN_CAP))?);
        let config = Config(codec.verb(nid, Verb::get_config_default())?);
        let role = match config.device() {
            Device::HeadphoneOut => Role::Headphones,
            Device::Speaker => Role::Speaker,
            _ => continue,
        };
        if !pin_caps.output() || config.port() == Port::None {
            continue;
        }
        let sensed = role == Role::Headphones
            && pin_caps.presence_detect()
            && matches!(config.port(), Port::Jack | Port::Both)
            && !config.jack_detect_override();
        if jacks.len == MAX_PINS && !sensed {
            jacks.skipped = jacks.skipped.saturating_add(1);
            continue;
        }
        let gain = match (caps.out_amp(), caps.amp_override()) {
            (false, _) => None,
            (true, true) => Some(codec.verb(nid, Verb::get_parameter(param::OUT_AMP_CAP))?),
            (true, false) => match group_amp {
                Some(amp) => Some(amp),
                None => {
                    let amp = codec.verb(group.nid, Verb::get_parameter(param::OUT_AMP_CAP))?;
                    group_amp = Some(amp);
                    Some(amp)
                }
            },
        };
        let control = codec.verb(nid, Verb::get_pin_control())? as u8;
        let eapd = match pin_caps.eapd() {
            true => codec.verb(nid, Verb::get_eapd())? as u8,
            false => 0,
        };
        jacks.keep(Pin {
            nid,
            role,
            caps: pin_caps,
            gain: gain.map(verb::amp_offset),
            sensed,
            unsolicited: caps.unsolicited(),
            control,
            eapd,
            ..blank
        });
    }
    jacks.tag();
    Ok(jacks)
}

impl<H: Host, R: Regs> Controller<H, R> {
    /// The open codec's jacks found and started. Each sensed headphone pin's
    /// path to the DAC the stream plays on is opened (powered, its inputs
    /// selected, its amplifiers unmuted, as the bring-up opens its own); one
    /// that does not reach that DAC is not sensed. The controller passes on
    /// unsolicited responses from here, and the sound goes to the speakers
    /// until a round confirms headphones ([`Jacks::start`]).
    pub fn jacks(&mut self, opened: &Opened) -> Result<(Jacks, Option<Route>), Error> {
        self.renew_budget(SETUP_OVER);
        let address = self.codec();
        let mut jacks = find(self, &opened.group, address)?;
        let dac = opened.path.dac();
        for i in 0..jacks.len {
            let pin = jacks.pins[i];
            if pin.role != Role::Headphones || !pin.sensed {
                continue;
            }
            // A pin whose graph the codec describes badly (a list too long, a
            // range with no start) is as unreachable as one with no way to
            // the DAC; a codec that stops answering, or the budget, is not.
            let path = match graph::path_to(self, &opened.group, pin.nid, dac) {
                Ok(path) => path,
                Err(Error::Codec(why)) if why != SETUP_OVER => None,
                Err(e) => return Err(e),
            };
            match path {
                Some(path) => self.open_hops(&opened.group, &path)?,
                None => {
                    jacks.pins[i].sensed = false;
                    jacks.unreachable = jacks.unreachable.saturating_add(1);
                }
            }
        }
        jacks.tag();
        self.enable_unsolicited();
        let route = jacks.start(self)?;
        Ok((jacks, route))
    }

    /// One round of jack service, to be run every so often (the debounce's
    /// two reads are a round apart): the unsolicited responses the RIRB
    /// holds when the round begins (those its own commands bring wait for
    /// the next), then a read of each sensed pin no event read. The round
    /// ends however it went. Returns where the sound moved, if it did.
    pub fn service_jacks(&mut self, jacks: &mut Jacks) -> Result<Option<Route>, Error> {
        self.renew_budget(ROUND_OVER);
        let round = self.jack_round(jacks);
        jacks.end_round();
        round
    }

    fn jack_round(&mut self, jacks: &mut Jacks) -> Result<Option<Route>, Error> {
        self.poll_responses()?;
        let mut moved = None;
        for _ in 0..self.unsolicited_held() {
            let Some(response) = self.next_unsolicited() else {
                break;
            };
            if let Event::Sensed {
                route: Some(route), ..
            } = jacks.event(self, response)?
            {
                moved = Some(route);
            }
        }
        if let Some(route) = jacks.poll_unread(self)? {
            moved = Some(route);
        }
        Ok(moved)
    }
}
