//! The AudioControl interface: its header, its terminals, units and clocks,
//! and the checks on the graph they make.

use crate::walk::Desc;
use crate::{Cap, Error, MAX_CHANNELS, MAX_ENTITIES, MAX_PINS, MAX_STREAMS, Version};

// Class-specific AudioControl subtypes (UAC1 A.5, UAC2 A.9).
const HEADER: u8 = 1;
const INPUT_TERMINAL: u8 = 2;
const OUTPUT_TERMINAL: u8 = 3;
const MIXER_UNIT: u8 = 4;
const SELECTOR_UNIT: u8 = 5;
const FEATURE_UNIT: u8 = 6;
const UAC1_PROCESSING_UNIT: u8 = 7;
const UAC1_EXTENSION_UNIT: u8 = 8;
const UAC2_EFFECT_UNIT: u8 = 7;
const UAC2_PROCESSING_UNIT: u8 = 8;
const UAC2_EXTENSION_UNIT: u8 = 9;
const CLOCK_SOURCE: u8 = 0x0A;
const CLOCK_SELECTOR: u8 = 0x0B;
const CLOCK_MULTIPLIER: u8 = 0x0C;
const SAMPLE_RATE_CONVERTER: u8 = 0x0D;

/// A UAC2 clock entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    /// bmAttributes (bits 0-1: external, internal fixed, variable or
    /// programmable) and bmControls (bits 0-1: the frequency control).
    Source { attributes: u8, controls: u8 },
    /// Picks one of its sources, a clock each.
    Selector,
    /// Scales its one source, a clock.
    Multiplier,
}

/// What a feature unit controls: bit 0 is the master channel, bit n channel n.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feature {
    /// Logical channels besides the master.
    pub channels: u8,
    pub mute: u32,
    pub volume: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    InputTerminal { terminal_type: u16, channels: u8 },
    OutputTerminal { terminal_type: u16 },
    Feature(Feature),
    Mixer,
    Selector,
    Processing,
    Extension,
    Effect,
    RateConverter,
    Clock(Clock),
}

/// A terminal, unit or clock, with the ids it takes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entity {
    pub id: u8,
    pub kind: Kind,
    sources: [u8; MAX_PINS],
    pins: u8,
    /// The clocks it is clocked by: a UAC2 terminal's one, a rate
    /// converter's two; 0 where there is none.
    clocks: [u8; 2],
}

impl Entity {
    fn new(id: u8, kind: Kind) -> Self {
        Self {
            id,
            kind,
            sources: [0; MAX_PINS],
            pins: 0,
            clocks: [0; 2],
        }
    }

    /// The ids it takes from: a unit's or output terminal's sources, a clock
    /// selector's or multiplier's clocks.
    pub fn sources(&self) -> &[u8] {
        &self.sources[..usize::from(self.pins)]
    }

    pub fn clocks(&self) -> impl Iterator<Item = u8> + '_ {
        self.clocks.iter().copied().filter(|&id| id != 0)
    }

    fn is_clock(&self) -> bool {
        matches!(self.kind, Kind::Clock(_))
    }

    fn source(mut self, id: u8) -> Self {
        self.sources[0] = id;
        self.pins = 1;
        self
    }

    /// Sources from `count` bytes at `at`, after the body is checked to hold them.
    fn pins(mut self, desc: &Desc, count: usize, at: usize) -> Result<Self, Error> {
        if count > MAX_PINS {
            return Err(Error::TooMany(Cap::Pins));
        }
        let body = desc.need(at + count)?;
        self.sources[..count].copy_from_slice(&body[at..at + count]);
        self.pins = count as u8;
        Ok(self)
    }
}

/// The AudioControl interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Control {
    pub version: Version,
    pub interface: u8,
    entities: [Option<Entity>; MAX_ENTITIES],
    count: usize,
    /// UAC1's streaming interfaces, from the header's baInterfaceNr.
    streams: [u8; MAX_STREAMS],
    stream_count: u8,
}

impl Control {
    /// Before the header is read.
    pub(crate) fn empty() -> Self {
        Self {
            version: Version::Uac1,
            interface: 0,
            entities: [None; MAX_ENTITIES],
            count: 0,
            streams: [0; MAX_STREAMS],
            stream_count: 0,
        }
    }

    /// From its class-specific header.
    pub(crate) fn header(interface: u8, desc: &Desc) -> Result<Self, Error> {
        desc.need(8)?;
        let version = match desc.u16(3) {
            0x0100 => Version::Uac1,
            0x0200 => Version::Uac2,
            other => return Err(Error::Version(other)),
        };
        let mut control = Self {
            version,
            interface,
            ..Self::empty()
        };
        if version == Version::Uac1 {
            // bInCollection, then its interface numbers.
            let count = usize::from(desc.body[7]);
            if count > MAX_STREAMS {
                return Err(Error::TooMany(Cap::Streams));
            }
            let body = desc.need(8 + count)?;
            control.streams[..count].copy_from_slice(&body[8..8 + count]);
            control.stream_count = count as u8;
        } else {
            desc.need(9)?;
        }
        Ok(control)
    }

    /// UAC1's streaming interfaces, as the header lists them; empty for
    /// UAC2, whose function is bounded by its interface association.
    pub fn streams(&self) -> &[u8] {
        &self.streams[..usize::from(self.stream_count)]
    }

    pub fn entities(&self) -> impl Iterator<Item = &Entity> {
        self.entities[..self.count].iter().flatten()
    }

    pub fn get(&self, id: u8) -> Option<&Entity> {
        self.entities().find(|entity| entity.id == id)
    }

    /// Reads one class-specific AudioControl descriptor after the header.
    pub(crate) fn add(&mut self, desc: &Desc) -> Result<(), Error> {
        let uac2 = self.version == Version::Uac2;
        let subtype = desc.need(3)?[2];
        if subtype == HEADER {
            // A second header adds nothing: the first one set the version.
            return Ok(());
        }
        let id = desc.need(4)?[3];
        let entity = match (subtype, uac2) {
            (INPUT_TERMINAL, false) => {
                desc.need(12)?;
                Entity::new(id, input(desc.u16(4), desc.body[7]))
            }
            (INPUT_TERMINAL, true) => {
                desc.need(17)?;
                let mut entity = Entity::new(id, input(desc.u16(4), desc.body[8]));
                entity.clocks[0] = desc.body[7];
                entity
            }
            (OUTPUT_TERMINAL, false) => {
                desc.need(9)?;
                Entity::new(id, output(desc.u16(4))).source(desc.body[7])
            }
            (OUTPUT_TERMINAL, true) => {
                desc.need(12)?;
                let mut entity = Entity::new(id, output(desc.u16(4))).source(desc.body[7]);
                entity.clocks[0] = desc.body[8];
                entity
            }
            (FEATURE_UNIT, _) => {
                Entity::new(id, Kind::Feature(feature(desc, uac2)?)).source(desc.body[4])
            }
            (MIXER_UNIT, _) => {
                let pins = desc.need(5)?[4];
                Entity::new(id, Kind::Mixer).pins(desc, usize::from(pins), 5)?
            }
            (SELECTOR_UNIT, _) => {
                let pins = desc.need(5)?[4];
                Entity::new(id, Kind::Selector).pins(desc, usize::from(pins), 5)?
            }
            (UAC1_PROCESSING_UNIT, false) | (UAC2_PROCESSING_UNIT, true) => {
                let pins = desc.need(7)?[6];
                Entity::new(id, Kind::Processing).pins(desc, usize::from(pins), 7)?
            }
            (UAC1_EXTENSION_UNIT, false) | (UAC2_EXTENSION_UNIT, true) => {
                let pins = desc.need(7)?[6];
                Entity::new(id, Kind::Extension).pins(desc, usize::from(pins), 7)?
            }
            (UAC2_EFFECT_UNIT, true) => Entity::new(id, Kind::Effect).source(desc.need(7)?[6]),
            (SAMPLE_RATE_CONVERTER, true) => {
                let body = desc.need(7)?;
                let mut entity = Entity::new(id, Kind::RateConverter).source(body[4]);
                entity.clocks = [body[5], body[6]];
                entity
            }
            (CLOCK_SOURCE, true) => {
                let body = desc.need(8)?;
                Entity::new(
                    id,
                    Kind::Clock(Clock::Source {
                        attributes: body[4],
                        controls: body[5],
                    }),
                )
            }
            (CLOCK_SELECTOR, true) => {
                let pins = desc.need(5)?[4];
                desc.need(7 + usize::from(pins))?;
                Entity::new(id, Kind::Clock(Clock::Selector)).pins(desc, usize::from(pins), 5)?
            }
            (CLOCK_MULTIPLIER, true) => {
                Entity::new(id, Kind::Clock(Clock::Multiplier)).source(desc.need(7)?[4])
            }
            // A subtype this version does not define is left out; anything
            // that references it is then refused as missing.
            _ => return Ok(()),
        };
        self.push(entity)
    }

    fn push(&mut self, entity: Entity) -> Result<(), Error> {
        if entity.id == 0 {
            return Err(Error::ZeroId);
        }
        if self.get(entity.id).is_some() {
            return Err(Error::DuplicateId(entity.id));
        }
        if self.count == MAX_ENTITIES {
            return Err(Error::TooMany(Cap::Entities));
        }
        self.entities[self.count] = Some(entity);
        self.count += 1;
        Ok(())
    }

    /// Checks the whole graph: each reference is there and of the right kind,
    /// and no chain of sources or clocks loops. Each step adds 1 to `work`.
    pub(crate) fn check(&self, work: &mut u32) -> Result<(), Error> {
        let mut index = [u8::MAX; 256];
        for (at, entity) in self.entities().enumerate() {
            index[usize::from(entity.id)] = at as u8;
            *work += 1;
        }
        let find = |id: u8| match index[usize::from(id)] {
            u8::MAX => Err(Error::Missing(id)),
            at => Ok(&self.entities[usize::from(at)]),
        };
        for entity in self.entities() {
            for &source in entity.sources() {
                *work += 1;
                let found = find(source)?.as_ref().ok_or(Error::Missing(source))?;
                if entity.is_clock() && !found.is_clock() {
                    return Err(Error::NotAClock(source));
                }
            }
            let terminal = matches!(
                entity.kind,
                Kind::InputTerminal { .. } | Kind::OutputTerminal { .. }
            );
            if terminal && self.version == Version::Uac2 && entity.clocks[0] == 0 {
                return Err(Error::Missing(0));
            }
            for clock in entity.clocks() {
                *work += 1;
                if !find(clock)?.as_ref().is_some_and(Entity::is_clock) {
                    return Err(Error::NotAClock(clock));
                }
            }
        }
        self.no_loops(&index, work)
    }

    /// A depth-first walk with an explicit stack, each entity entered once:
    /// a source still on the stack is a loop.
    fn no_loops(&self, index: &[u8; 256], work: &mut u32) -> Result<(), Error> {
        const NEW: u8 = 0;
        const OPEN: u8 = 1;
        const DONE: u8 = 2;
        let mut state = [NEW; MAX_ENTITIES];
        let mut stack = [(0u8, 0u8); MAX_ENTITIES];
        let edges = |at: usize| {
            let entity = self.entities[at].as_ref();
            entity
                .into_iter()
                .flat_map(|entity| entity.sources().iter().copied().chain(entity.clocks()))
        };
        for root in 0..self.count {
            if state[root] != NEW {
                continue;
            }
            state[root] = OPEN;
            stack[0] = (root as u8, 0);
            let mut depth = 1;
            while depth > 0 {
                *work += 1;
                let (at, next) = stack[depth - 1];
                let at = usize::from(at);
                match edges(at).nth(usize::from(next)) {
                    None => {
                        state[at] = DONE;
                        depth -= 1;
                    }
                    Some(id) => {
                        stack[depth - 1].1 = next + 1;
                        let to = usize::from(index[usize::from(id)]);
                        match state[to] {
                            OPEN => return Err(Error::Loop(id)),
                            DONE => {}
                            _ => {
                                state[to] = OPEN;
                                stack[depth] = (to as u8, 0);
                                depth += 1;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The clock source a UAC2 terminal runs from, through multipliers and
    /// each selector's first input; the one to ask for rates and set the rate
    /// on. None for UAC1, or a terminal without a clock.
    pub fn clock_source(&self, terminal: u8) -> Option<u8> {
        let mut id = self.get(terminal)?.clocks[0];
        for _ in 0..MAX_ENTITIES {
            let entity = self.get(id)?;
            match entity.kind {
                Kind::Clock(Clock::Source { .. }) => return Some(id),
                Kind::Clock(_) => id = *entity.sources().first()?,
                _ => return None,
            }
        }
        None
    }

    /// The first feature unit upstream of `terminal`, through each unit's
    /// first source: the one with the stream's volume and mute.
    pub fn feature_before(&self, terminal: u8) -> Option<(u8, Feature)> {
        let mut id = *self.get(terminal)?.sources().first()?;
        for _ in 0..MAX_ENTITIES {
            let entity = self.get(id)?;
            match entity.kind {
                Kind::Feature(feature) => return Some((id, feature)),
                Kind::InputTerminal { .. } => return None,
                _ => id = *entity.sources().first()?,
            }
        }
        None
    }

    /// The output terminal an input terminal reaches, through units' first
    /// sources: where a USB streaming input (playback) comes out.
    pub fn output_after(&self, terminal: u8) -> Option<u8> {
        self.entities()
            .filter(|entity| matches!(entity.kind, Kind::OutputTerminal { .. }))
            .find(|output| self.reaches(output.id, terminal))
            .map(|output| output.id)
    }

    fn reaches(&self, from: u8, to: u8) -> bool {
        let mut id = from;
        for _ in 0..MAX_ENTITIES {
            let Some(next) = self.get(id).and_then(|entity| entity.sources().first()) else {
                return false;
            };
            if *next == to {
                return true;
            }
            id = *next;
        }
        false
    }
}

fn input(terminal_type: u16, channels: u8) -> Kind {
    Kind::InputTerminal {
        terminal_type,
        channels,
    }
}

fn output(terminal_type: u16) -> Kind {
    Kind::OutputTerminal { terminal_type }
}

/// A feature unit's controls: UAC1 has bControlSize bytes per channel with
/// mute at bit 0 and volume at bit 1; UAC2 has four bytes per channel, two
/// bits per control, with mute at bits 0-1 and volume at bits 2-3.
fn feature(desc: &Desc, uac2: bool) -> Result<Feature, Error> {
    let (size, first, tail) = match uac2 {
        false => match desc.need(7)?[5] {
            0 => return Err(Error::BadControlSize),
            size => (usize::from(size), 6, 1),
        },
        true => (4, 5, 1),
    };
    let room = desc.need(first + size + tail)?.len() - first - tail;
    let slots = room / size;
    if slots - 1 > MAX_CHANNELS {
        return Err(Error::TooMany(Cap::Channels));
    }
    let mut out = Feature {
        channels: (slots - 1) as u8,
        mute: 0,
        volume: 0,
    };
    for slot in 0..slots {
        let at = first + slot * size;
        let (mute, volume) = match uac2 {
            false => {
                let bits = desc.body[at];
                (bits & 1 != 0, bits & 2 != 0)
            }
            true => {
                let bits = desc.u32(at);
                (bits & 0b11 != 0, bits & 0b1100 != 0)
            }
        };
        out.mute |= u32::from(mute) << slot;
        out.volume |= u32::from(volume) << slot;
    }
    Ok(out)
}
