//! Jack detection over the fake controller and codec: headphones plugged and
//! pulled by unsolicited response and by polling, the speakers switched to
//! match; then a hostile codec and link (tags nobody owns, other codecs,
//! flapping presence, a pin wired to nothing that says it is plugged, no
//! headphone pin, too many jack pins, a flood of responses); and the work,
//! counted per thread: nothing in the jack code allocates.

#[path = "../../testkit/hostile.rs"]
mod hostile;

#[path = "../src/tests/fake.rs"]
mod fake;

use fake::*;
use hda::jack::{self, Event, MAX_PINS, Role, Route};
use hda::regs::{CORBCTL, GCTL, GCTL_CRST, GCTL_UNSOL, RING_RUN};
use hda::verb::{EAPD, PIN_HP_ENABLE, PIN_OUT_ENABLE, Response, Verb, param};
use hda::{Codec, Controller, Error, FunctionGroup, Regs};

/// Pin caps: presence detect, and a sense measurement needed first.
const PRESENCE: u32 = 1 << 2;
const TRIGGER: u32 = 1 << 1;
/// Widget caps: unsolicited responses.
const UNSOL: u32 = 1 << 7;
/// A headphone jack's configuration default with nothing wired to it, and
/// one whose board overrides presence detect (misc bit 8).
const HP_UNWIRED: u32 = 0x4221_4020;
const HP_OVERRIDE: u32 = 0x0221_4120;

const SPEAKER_PIN: u8 = 0x14;
const HP_PIN: u8 = 0x15;

/// A laptop's codec: DAC 2 feeding an internal speaker (0x14, EAPD, an
/// output amplifier) and a headphone jack (0x15, presence detect,
/// unsolicited responses, EAPD, an output amplifier), nothing plugged in.
fn laptop() -> FakeCodec {
    let mut c = FakeCodec::default();
    c.node(0).params.extend([
        (param::VENDOR_ID, 0x10EC_0269),
        (param::NODE_COUNT, 0x0001_0001),
    ]);
    c.node(1).params.extend([
        (param::FUNCTION_GROUP_TYPE, 0x01),
        (param::NODE_COUNT, 0x0002_0016),
        (param::OUT_AMP_CAP, 0x8005_4040),
    ]);
    c.widget(0x02, DAC | STEREO | OUT_AMP);
    let speaker = c.widget(SPEAKER_PIN, PIN | STEREO | OUT_AMP | CONN_LIST);
    speaker.params.insert(param::PIN_CAP, PIN_OUT | PIN_EAPD);
    speaker.config = SPEAKER;
    speaker.conns = vec![0x02];
    let hp = c.widget(HP_PIN, PIN | STEREO | OUT_AMP | CONN_LIST | UNSOL);
    hp.params
        .insert(param::PIN_CAP, PIN_OUT | PIN_HP | PIN_EAPD | PRESENCE);
    hp.config = HEADPHONES;
    hp.conns = vec![0x02];
    hp.sense = vec![false];
    c
}

/// From the next read on, `nid` reads `sense` in turn, the last one after.
fn plug(regs: &FakeRegs, nid: u8, sense: &[bool]) {
    let mut s = regs.state();
    s.codec.node(nid).sense = sense.to_vec();
    s.codec.sense_reads.insert(nid, 0);
}

/// The last value `verb12` set on `nid`.
fn last_set(regs: &FakeRegs, nid: u8, verb12: u32) -> Option<u8> {
    let s = regs.state();
    s.codec
        .sets
        .iter()
        .rev()
        .find(|&&(n, bits)| n == nid && bits >> 8 == verb12)
        .map(|&(_, bits)| bits as u8)
}

/// Pin control and EAPD of `nid`, as last set.
fn driven(regs: &FakeRegs, nid: u8) -> (Option<u8>, Option<u8>) {
    (last_set(regs, nid, 0x707), last_set(regs, nid, 0x70C))
}

fn sense_reads(regs: &FakeRegs, nid: u8) -> usize {
    regs.state()
        .codec
        .sense_reads
        .get(&nid)
        .copied()
        .unwrap_or(0)
}

/// An unsolicited response with `tag` from the codec at `codec`.
fn unsolicited(regs: &FakeRegs, codec: u8, tag: u8) -> bool {
    regs.state()
        .unsolicited_from(codec, (u32::from(tag) << 26) | 0x1234)
}

type Fake<'a> = Controller<FakeHost, &'a FakeRegs>;

fn open_on(regs: &FakeRegs) -> (Fake<'_>, hda::Opened) {
    let mut hda = Controller::new(FakeHost::default(), regs);
    let opened = hda.open().unwrap();
    (hda, opened)
}

#[test]
fn headphones_plugged_and_pulled_by_unsolicited_response() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, opened) = open_on(&regs);
    assert_eq!(regs.read32(GCTL) & GCTL_UNSOL, 0, "a reset leaves it off");
    let (mut jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!(route, Some(Route::Speakers));
    assert_ne!(regs.read32(GCTL) & GCTL_UNSOL, 0, "GCTL.UNSOL is on");
    let pins = jacks.pins();
    assert_eq!(pins.len(), 2);
    assert_eq!((pins[0].nid, pins[0].role), (SPEAKER_PIN, Role::Speaker));
    assert!(!pins[0].sensed);
    assert_eq!(
        (pins[1].nid, pins[1].tag, pins[1].sensed),
        (HP_PIN, 2, true)
    );
    assert_eq!(pins[1].gain, Some(0x40));
    assert!(
        regs.state()
            .codec
            .sent(HP_PIN, Verb::set_unsolicited_enable(2))
    );
    assert_eq!(
        driven(&regs, SPEAKER_PIN),
        (Some(PIN_OUT_ENABLE), Some(EAPD))
    );
    assert_eq!(driven(&regs, HP_PIN), (Some(0), Some(0)));

    // Plugged: the codec says so, the first read is not yet trusted, and the
    // next round's agrees.
    plug(&regs, HP_PIN, &[true]);
    assert!(unsolicited(&regs, 0, 2));
    assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    assert_eq!(sense_reads(&regs, HP_PIN), 1, "the event's read, no poll");
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Headphones)));
    assert_eq!(jacks.route(), Some(Route::Headphones));
    assert_eq!(
        driven(&regs, HP_PIN),
        (Some(PIN_OUT_ENABLE | PIN_HP_ENABLE), Some(EAPD))
    );
    assert_eq!(driven(&regs, SPEAKER_PIN), (Some(0), Some(0)));
    let s = regs.state();
    assert!(s.codec.sent(HP_PIN, Verb::set_amp(true, 0, false, 0x40)));
    assert!(
        s.codec
            .sent(SPEAKER_PIN, Verb::set_amp(true, 0, true, 0x40))
    );
    drop(s);
    assert_eq!(
        hda.service_jacks(&mut jacks),
        Ok(None),
        "no change, no move"
    );

    // Pulled.
    plug(&regs, HP_PIN, &[false]);
    assert!(unsolicited(&regs, 0, 2));
    assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Speakers)));
    assert_eq!(
        driven(&regs, SPEAKER_PIN),
        (Some(PIN_OUT_ENABLE), Some(EAPD))
    );
    assert_eq!(driven(&regs, HP_PIN), (Some(0), Some(0)));
    assert_eq!(jacks.ignored, Default::default());
}

#[test]
fn a_jack_with_no_unsolicited_responses_is_polled() {
    let mut codec = laptop();
    let hp = codec.widget(HP_PIN, PIN | STEREO | CONN_LIST);
    hp.params
        .insert(param::PIN_CAP, PIN_OUT | PIN_HP | PRESENCE | TRIGGER);
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    let pin = jacks.pins()[1];
    assert_eq!((pin.tag, pin.sensed, pin.gain), (0, true, None));
    assert!(
        !regs
            .state()
            .codec
            .sets
            .iter()
            .any(|&(_, b)| b >> 8 == 0x708)
    );
    plug(&regs, HP_PIN, &[true]);
    assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Headphones)));
    // No EAPD on this pin; the headphone amplifier is on.
    assert_eq!(
        driven(&regs, HP_PIN),
        (Some(PIN_OUT_ENABLE | PIN_HP_ENABLE), None)
    );
    // Each read was after a sense measurement.
    let s = regs.state();
    let measured = s
        .codec
        .sets
        .iter()
        .filter(|&&s| s == (HP_PIN, Verb::execute_pin_sense().bits()))
        .count();
    assert_eq!(measured, 3, "one at the start and one each round");
}

#[test]
fn headphones_in_at_start_play_from_the_first_round() {
    // The start's read is confirmed by the first round's, a round apart.
    let mut codec = laptop();
    codec.node(HP_PIN).sense = vec![true];
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!(route, Some(Route::Speakers));
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Headphones)));
    // A bounce at the start is not confirmed.
    let mut codec = laptop();
    codec.node(HP_PIN).sense = vec![true, false, false];
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!(route, Some(Route::Speakers));
    assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    assert_eq!(hda.service_jacks(&mut jacks), Ok(None), "absent and agreed");
}

#[test]
fn unowned_tags_and_other_codecs_are_passed_over() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    plug(&regs, HP_PIN, &[true]);
    // Tag 1 is the speaker's slot, which sends none; 0 and 63 are nobody's.
    for tag in [0, 1, 9, 63] {
        assert!(unsolicited(&regs, 0, tag));
    }
    // The headphones' own tag, from codecs at other addresses.
    for codec in [1, 3, 15] {
        assert!(unsolicited(&regs, codec, 2));
    }
    hda.poll_responses().unwrap();
    let mut events = vec![];
    while let Some(r) = hda.next_unsolicited() {
        events.push(jacks.event(&mut hda, r).unwrap());
    }
    assert_eq!(
        events,
        [
            Event::UnownedTag(0),
            Event::UnownedTag(1),
            Event::UnownedTag(9),
            Event::UnownedTag(63),
            Event::OtherCodec(1),
            Event::OtherCodec(3),
            Event::OtherCodec(15),
        ]
    );
    assert_eq!(sense_reads(&regs, HP_PIN), 0, "none of them read the pin");
    assert_eq!(
        (jacks.ignored.unowned_tag, jacks.ignored.other_codec),
        (4, 3)
    );
    // A solicited response handed in out of turn is passed over too.
    let stray = Response {
        value: 2 << 26,
        codec: 0,
        unsolicited: false,
    };
    assert_eq!(jacks.event(&mut hda, stray), Ok(Event::Solicited));
    assert_eq!(jacks.route(), Some(Route::Speakers));
}

#[test]
fn flapping_presence_never_switches() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    let flaps: Vec<bool> = (0..400).map(|i| i % 2 == 0).collect();
    plug(&regs, HP_PIN, &flaps);
    for round in 0..100 {
        // Half the rounds with an event as well, which reads in the poll's
        // place.
        if round % 2 == 0 {
            assert!(unsolicited(&regs, 0, 2));
        }
        assert_eq!(hda.service_jacks(&mut jacks), Ok(None), "round {round}");
    }
    assert_eq!(jacks.route(), Some(Route::Speakers));
    assert_eq!(sense_reads(&regs, HP_PIN), 100, "one read a round");
    // Once it settles, the second agreeing read switches.
    plug(&regs, HP_PIN, &[true]);
    assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Headphones)));
}

#[test]
fn a_pin_wired_to_nothing_that_says_it_is_plugged_is_not_read() {
    let mut codec = laptop();
    // An unwired headphone jack and an overridden one, both always present.
    for (nid, config) in [(0x16, HP_UNWIRED), (0x17, HP_OVERRIDE)] {
        let pin = codec.widget(nid, PIN | STEREO | CONN_LIST | UNSOL);
        pin.params
            .insert(param::PIN_CAP, PIN_OUT | PIN_HP | PRESENCE);
        pin.config = config;
        pin.conns = vec![0x02];
        pin.sense = vec![true];
    }
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!(route, Some(Route::Speakers));
    let kept: Vec<_> = jacks.pins().iter().map(|p| (p.nid, p.sensed)).collect();
    assert_eq!(kept, [(SPEAKER_PIN, false), (HP_PIN, true), (0x17, false)]);
    for _ in 0..4 {
        assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    }
    assert_eq!(sense_reads(&regs, 0x16) + sense_reads(&regs, 0x17), 0);
    let s = regs.state();
    assert!(!s.codec.sets.iter().any(|&(n, _)| n == 0x16));
    assert!(
        !s.codec.sets.iter().any(|&(n, _)| n == 0x17),
        "an unsensed headphone pin is left alone"
    );
}

#[test]
fn no_headphone_pin_switches_nothing() {
    let mut codec = laptop();
    codec.nodes.remove(&HP_PIN);
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    let before = regs.state().codec.sets.len();
    let (mut jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!(route, None);
    assert!(!jacks.switches());
    assert_eq!(jacks.pins().len(), 1);
    for _ in 0..3 {
        assert!(unsolicited(&regs, 0, 1));
        assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    }
    assert_eq!(regs.state().codec.sets.len(), before, "nothing sent");
    assert_eq!(jacks.ignored.unowned_tag, 3);
}

/// DAC 2, then `count` headphone jacks from node 3 on, every one plugged.
fn many_jacks(count: u8) -> FakeCodec {
    let mut c = laptop();
    c.nodes.retain(|&nid, _| nid <= 2);
    c.node(1)
        .params
        .insert(param::NODE_COUNT, 0x0002_0001 + u32::from(count));
    for nid in 3..3 + count {
        let pin = c.widget(nid, PIN | STEREO | CONN_LIST | UNSOL);
        pin.conns = vec![0x02];
        pin.params
            .insert(param::PIN_CAP, PIN_OUT | PIN_HP | PRESENCE);
        pin.config = HEADPHONES;
        pin.sense = vec![true];
    }
    c
}

#[test]
fn jack_pins_are_capped() {
    let codec = many_jacks(200);
    let regs = FakeRegs::new(codec.clone());
    let group = FunctionGroup {
        nid: 1,
        first: 2,
        count: 201,
    };
    let mut codec = codec;
    let mut jacks = jack::find(&mut codec, &group, 0).unwrap();
    assert_eq!(jacks.pins().len(), MAX_PINS);
    assert_eq!(jacks.skipped, 200 - MAX_PINS as u16);
    let tags: Vec<u8> = jacks.pins().iter().map(|p| p.tag).collect();
    assert_eq!(tags, (1..=MAX_PINS as u8).collect::<Vec<_>>());
    assert_eq!(jacks.start(&mut codec), Ok(Some(Route::Speakers)));
    assert_eq!(codec.sense_reads.len(), MAX_PINS, "only kept pins are read");
    assert_eq!(jacks.poll(&mut codec), Ok(Some(Route::Headphones)));
    // Over the controller, each round within the verb budget.
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!(
        (jacks.pins().len(), route),
        (MAX_PINS, Some(Route::Speakers))
    );
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Headphones)));
    for _ in 0..3 {
        assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    }
}

#[test]
fn a_flood_of_unsolicited_responses_is_held_to_a_bound() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    plug(&regs, HP_PIN, &[true]);
    let mut sent = 0;
    // The RIRB holds 256; the controller keeps 16 and counts the rest.
    for i in 0..200u32 {
        sent += usize::from(unsolicited(&regs, 0, if i % 2 == 0 { 2 } else { 40 }));
    }
    assert_eq!(sent, 200);
    let before = regs.state().commands;
    let moved = hda.service_jacks(&mut jacks).unwrap();
    let commands = regs.state().commands - before;
    assert_eq!(hda.unsolicited_dropped(), 200 - 16);
    assert_eq!(jacks.ignored.unowned_tag, 8);
    // Eight events for the pin: one read it, seven were coalesced, the poll
    // left it, and nothing switched on one read.
    assert_eq!(jacks.ignored.coalesced, 7);
    assert_eq!(moved, None);
    assert_eq!(sense_reads(&regs, HP_PIN), 1);
    assert_eq!(commands, 1);
    assert_eq!(hda.next_unsolicited(), None);
    // The next round's read confirms it.
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Headphones)));
}

#[test]
fn without_gctl_unsol_the_controller_drops_them() {
    let regs = FakeRegs::new(laptop());
    let (_hda, _) = open_on(&regs);
    assert!(
        !unsolicited(&regs, 0, 2),
        "dropped before jacks() turns it on"
    );
}

#[test]
fn a_codec_that_stops_answering_is_an_error() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    regs.state().codec.silent = true;
    assert!(matches!(
        hda.service_jacks(&mut jacks),
        Err(Error::NoResponse { nid: HP_PIN, .. })
    ));
    // The rings stopped: no late answer is taken for a later command.
    assert!(matches!(
        hda.service_jacks(&mut jacks),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn a_codec_that_misses_a_round_is_read_again_once_the_rings_restart() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    assert_eq!(hda.restart_rings(), Ok(()), "running: nothing to do");
    regs.state().codec.silent = true;
    assert!(matches!(
        hda.service_jacks(&mut jacks),
        Err(Error::NoResponse { nid: HP_PIN, .. })
    ));
    // Back (after a power transition, say): the rings run again, and the
    // headphones plugged meanwhile are confirmed as ever.
    regs.state().codec.silent = false;
    plug(&regs, HP_PIN, &[true]);
    assert_eq!(hda.restart_rings(), Ok(()));
    assert_ne!(regs.read8(CORBCTL) & RING_RUN, 0);
    assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    assert!(unsolicited(&regs, 0, 2), "GCTL.UNSOL is kept");
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Headphones)));
    // A stop is for good: the rings are not started again after it.
    regs.state().codec.silent = true;
    assert!(hda.service_jacks(&mut jacks).is_err());
    hda.stop().unwrap();
    regs.state().codec.silent = false;
    assert_eq!(hda.restart_rings(), Ok(()));
    assert_eq!(regs.read8(CORBCTL) & RING_RUN, 0);
    assert!(matches!(
        hda.service_jacks(&mut jacks),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn unsolicited_responses_are_turned_off_again_when_nothing_switches() {
    let mut codec = laptop();
    codec.nodes.remove(&HP_PIN);
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    let (jacks, _) = hda.jacks(&opened).unwrap();
    assert!(!jacks.switches());
    hda.disable_unsolicited();
    assert_eq!(regs.read32(GCTL) & GCTL_UNSOL, 0);
    assert_ne!(regs.read32(GCTL) & GCTL_CRST, 0, "still out of reset");
    assert!(!unsolicited(&regs, 0, 1), "the controller drops them");
}

/// A codec that holds nothing on the heap, so what allocates is the jack
/// code's: every node a headphone jack with unsolicited responses, whose
/// presence flips every `flap` reads (0: never).
struct Board {
    flap: u32,
    reads: u32,
}

impl Codec for Board {
    fn verb(&mut self, nid: u8, verb: Verb) -> Result<u32, Error> {
        let bits = verb.bits();
        Ok(match (nid, bits >> 8, bits & 0xFF) {
            (1, 0xF00, 0x09) => 0,
            (_, 0xF00, 0x09) => PIN | OUT_AMP | UNSOL,
            (_, 0xF00, 0x0C) => PIN_OUT | PIN_HP | PIN_EAPD | PRESENCE,
            (_, 0xF00, 0x12) => 0x8005_3030,
            (_, 0xF1C, _) => HEADPHONES,
            (_, 0xF09, _) => {
                self.reads += 1;
                match self.flap {
                    0 => 0,
                    flap => ((self.reads / flap) % 2) << 31,
                }
            }
            _ => 0,
        })
    }
}

#[test]
fn the_jack_code_allocates_nothing() {
    for (count, flap) in [(2, 0), (200, 1), (255, 3), (8, 1000)] {
        let mut board = Board { flap, reads: 0 };
        let group = FunctionGroup {
            nid: 1,
            first: 2,
            count,
        };
        let ((), peak) = hostile::peak_alloc(|| {
            let mut jacks = jack::find(&mut board, &group, 0).unwrap();
            jacks.start(&mut board).unwrap();
            for round in 0..2_000u32 {
                let tag = (round % 64) as u8;
                let r = Response {
                    value: u32::from(tag) << 26,
                    codec: (round % 3) as u8,
                    unsolicited: round % 5 != 0,
                };
                jacks.event(&mut board, r).unwrap();
                jacks.poll(&mut board).unwrap();
            }
        });
        assert_eq!(peak, 0, "{count} pins flapping every {flap}");
    }
}

#[test]
fn two_events_for_one_pin_in_a_round_are_one_read() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    // A jack bouncing with two responses a round: one read a round, so
    // t then f in turn, and nothing is confirmed.
    plug(&regs, HP_PIN, &[true, false, true, false, true, false]);
    for round in 0..6 {
        assert!(unsolicited(&regs, 0, 2));
        assert!(unsolicited(&regs, 0, 2));
        assert_eq!(hda.service_jacks(&mut jacks), Ok(None), "round {round}");
    }
    assert_eq!(sense_reads(&regs, HP_PIN), 6);
    assert_eq!(jacks.ignored.coalesced, 6);
    assert_eq!(jacks.route(), Some(Route::Speakers));
}

#[test]
fn a_round_handles_only_what_was_held_when_it_began() {
    // The codec sends the headphones' tag before every answer, so each
    // command in a round brings another response.
    let regs = FakeRegs::new(laptop());
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    regs.state().chatter = Some(2 << 26);
    assert!(unsolicited(&regs, 0, 2));
    plug(&regs, HP_PIN, &[true]);
    for round in 0..20 {
        let before = regs.state().commands;
        let moved = hda.service_jacks(&mut jacks);
        let commands = regs.state().commands - before;
        assert!(moved.is_ok(), "round {round}: {moved:?}");
        if round == 0 {
            // The round's own read brought one response, left for the next.
            assert_eq!(hda.unsolicited_held(), 1);
        }
        // One read, and a switch's six commands at most.
        assert!(commands <= 7, "round {round}: {commands} commands");
    }
    assert_eq!(jacks.route(), Some(Route::Headphones));
    // Every round read the pin once: none was left marked read.
    assert_eq!(sense_reads(&regs, HP_PIN), 20);
}

/// Speaker on DAC 2; headphones whose list is `hp_conns`, with DAC 3.
fn two_dacs(hp_conns: Vec<u16>) -> FakeCodec {
    let mut c = laptop();
    c.widget(0x03, DAC | STEREO | POWER);
    let hp = c.widget(HP_PIN, PIN | STEREO | OUT_AMP | CONN_LIST | UNSOL | POWER);
    hp.conns = hp_conns;
    c
}

#[test]
fn headphones_on_a_dac_of_their_own_are_not_switched_to() {
    let regs = FakeRegs::new(two_dacs(vec![0x03]));
    let (mut hda, opened) = open_on(&regs);
    assert_eq!(opened.path.dac(), 0x02);
    let (mut jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!((route, jacks.unreachable), (None, 1));
    assert!(!jacks.pins()[1].sensed);
    assert_eq!(jacks.pins()[1].tag, 0);
    plug(&regs, HP_PIN, &[true]);
    for _ in 0..3 {
        assert_eq!(hda.service_jacks(&mut jacks), Ok(None));
    }
    assert_eq!(sense_reads(&regs, HP_PIN), 0);
}

#[test]
fn headphones_get_their_path_to_the_streaming_dac_opened() {
    // DAC 3 comes first in the pin's list; the stream plays on DAC 2.
    let regs = FakeRegs::new(two_dacs(vec![0x03, 0x02]));
    let (mut hda, opened) = open_on(&regs);
    let (mut jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!(route, Some(Route::Speakers));
    let s = regs.state();
    assert!(s.codec.sent(HP_PIN, Verb::set_connection_select(1)));
    assert!(s.codec.sent(HP_PIN, Verb::set_power_state(0)));
    assert!(!s.codec.sets.iter().any(|&(n, _)| n == 0x03), "DAC 3 left");
    drop(s);
    plug(&regs, HP_PIN, &[true]);
    hda.service_jacks(&mut jacks).unwrap();
    assert_eq!(hda.service_jacks(&mut jacks), Ok(Some(Route::Headphones)));
}

#[test]
fn only_the_output_and_eapd_bits_change() {
    let mut codec = laptop();
    // BTL with EAPD, In Enable and VRef 80% on the speaker; In Enable and
    // VRef 80% on the jack.
    codec.node(SPEAKER_PIN).gets.insert(0xF0C, 0x03);
    codec.node(SPEAKER_PIN).gets.insert(0xF07, 0x24);
    codec.node(HP_PIN).gets.insert(0xF07, 0x24);
    codec.node(HP_PIN).gets.insert(0xF0C, 0x01);
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    // The bring-up's path is the speaker's: its other bits are kept too.
    assert_eq!(opened.path.pin(), SPEAKER_PIN);
    assert_eq!(
        driven(&regs, SPEAKER_PIN),
        (Some(0x24 | PIN_OUT_ENABLE), Some(0x03))
    );
    let (mut jacks, _) = hda.jacks(&opened).unwrap();
    assert_eq!(
        driven(&regs, SPEAKER_PIN),
        (Some(0x24 | PIN_OUT_ENABLE), Some(0x03))
    );
    assert_eq!(driven(&regs, HP_PIN), (Some(0x24), Some(0x01)));
    plug(&regs, HP_PIN, &[true]);
    hda.service_jacks(&mut jacks).unwrap();
    hda.service_jacks(&mut jacks).unwrap();
    assert_eq!(driven(&regs, SPEAKER_PIN), (Some(0x24), Some(0x01)));
    assert_eq!(
        driven(&regs, HP_PIN),
        (Some(0x24 | PIN_OUT_ENABLE | PIN_HP_ENABLE), Some(0x03))
    );
}

#[test]
fn sensed_jacks_are_kept_before_other_pins() {
    // Ten speakers at the lowest nodes, then the one headphone jack.
    let mut c = laptop();
    c.nodes.remove(&SPEAKER_PIN);
    for nid in 0x04..0x0E {
        let speaker = c.widget(nid, PIN | STEREO | CONN_LIST);
        speaker.params.insert(param::PIN_CAP, PIN_OUT);
        speaker.config = SPEAKER;
        speaker.conns = vec![0x02];
    }
    let regs = FakeRegs::new(c);
    let (mut hda, opened) = open_on(&regs);
    let (jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!(jacks.pins().len(), MAX_PINS);
    assert_eq!(jacks.skipped, 3);
    let hp = jacks.pins().iter().find(|p| p.nid == HP_PIN).unwrap();
    assert!(hp.sensed && hp.tag != 0);
    assert_eq!(route, Some(Route::Speakers));
}

/// The node of an analogue loopback mixer, whose inputs are pins.
const LOOPBACK: u8 = 0x0B;

#[test]
fn no_path_runs_through_another_pin() {
    // The headphones reach their own DAC 3 and the loopback mixer, whose
    // inputs are the two pins; the speaker reaches DAC 2. Through the
    // speaker pin is no path: the mixer hears the pins' inputs.
    let mut codec = two_dacs(vec![0x03, u16::from(LOOPBACK)]);
    codec
        .widget(LOOPBACK, MIXER | STEREO | IN_AMP | CONN_LIST)
        .conns = vec![u16::from(HP_PIN), u16::from(SPEAKER_PIN)];
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    assert_eq!(opened.path.dac(), 0x02);
    let (jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!((route, jacks.unreachable), (None, 1));
    let s = regs.state();
    assert!(!s.codec.sets.iter().any(|&(n, _)| n == LOOPBACK));
}

#[test]
fn a_badly_described_branch_makes_only_its_pin_unreachable() {
    // The headphones' one way on is a mixer claiming 40 connections.
    let mut codec = two_dacs(vec![u16::from(LOOPBACK)]);
    let mixer = codec.widget(LOOPBACK, MIXER | STEREO | CONN_LIST);
    mixer.conns = vec![0x02];
    mixer.length = Some(40);
    let regs = FakeRegs::new(codec);
    let (mut hda, opened) = open_on(&regs);
    let (jacks, route) = hda.jacks(&opened).unwrap();
    assert_eq!((route, jacks.unreachable), (None, 1));
    assert_ne!(regs.read32(GCTL) & GCTL_UNSOL, 0, "set up all the same");
}

#[test]
fn a_direct_caller_reads_again_after_each_poll() {
    // Without the controller: find, start, then event and poll in turn.
    let mut codec = laptop();
    codec.node(HP_PIN).sense = vec![false, true];
    let group = FunctionGroup {
        nid: 1,
        first: 2,
        count: 0x16,
    };
    let mut jacks = jack::find(&mut codec, &group, 0).unwrap();
    assert_eq!(jacks.start(&mut codec), Ok(Some(Route::Speakers)));
    let event = Response {
        value: 2 << 26,
        codec: 0,
        unsolicited: true,
    };
    let first = jacks.event(&mut codec, event).unwrap();
    assert_eq!(
        first,
        Event::Sensed {
            nid: HP_PIN,
            route: None
        }
    );
    assert_eq!(jacks.poll(&mut codec), Ok(None), "read by the event");
    // The poll ended the round, so the next event reads and confirms.
    let second = jacks.event(&mut codec, event).unwrap();
    assert_eq!(
        second,
        Event::Sensed {
            nid: HP_PIN,
            route: Some(Route::Headphones)
        }
    );
    assert_eq!(jacks.poll(&mut codec), Ok(None));
    assert_eq!(codec.sense_reads[&HP_PIN], 3);
}
