//! The jack service's rounds over the fake controller and codec: the count of
//! failed rounds, given up on the third in a row and started again by one
//! that runs; what giving up does to a controller kept for its jacks and to
//! one that plays the tone; a ring restart that fails, which keeps its page;
//! and a controller that holds a late answer across a restart, with answers
//! that come at once or, as on a real link, some time after their command.

#[path = "../src/tests/fake.rs"]
mod fake;

use fake::*;
use hda::regs::{CORBCTL, CORBLBASE, GCTL, GCTL_CRST, GCTL_UNSOL, RING_RUN, SD_CTL0, SD_RUN, sd};
use hda::verb::{Verb, param};
use hda::{Controller, Error, JACK_TRIES, JackService, Regs, Round, Route};

type Fake<'a> = Controller<FakeHost, &'a FakeRegs>;

const NOT_THE_NODES: &str =
    "after the rings restarted, the node count read back is not the codec's";

/// The laptop's controller opened, a tone queued when `tone`, and its jacks
/// handed to a service.
fn serviced(regs: &FakeRegs, tone: bool) -> (Fake<'_>, JackService) {
    let mut hda = Controller::new(FakeHost::default(), regs);
    let opened = hda.open().unwrap();
    if tone {
        hda.start_tone(&opened).unwrap();
    }
    let (jacks, _) = hda.jacks(&opened).unwrap();
    assert!(jacks.switches());
    (hda, JackService::new(jacks, tone))
}

fn silent(regs: &FakeRegs, silent: bool) {
    regs.state().codec.silent = silent;
}

#[test]
fn the_jacks_are_given_up_on_the_third_failed_round_in_a_row() {
    assert_eq!(JACK_TRIES, 3);
    let regs = FakeRegs::new(laptop());
    let (mut hda, mut jacks) = serviced(&regs, false);
    assert_eq!(jacks.round(&mut hda), Round::Ran(None));
    // Two failures, the second the restart's own read; then a round that
    // runs starts the count again.
    silent(&regs, true);
    assert!(matches!(
        jacks.round(&mut hda),
        Round::Failed(Error::NoResponse { nid: HP_PIN, .. })
    ));
    assert!(matches!(
        jacks.round(&mut hda),
        Round::Failed(Error::NoResponse { nid: 0, .. })
    ));
    assert_eq!(jacks.failed(), 2);
    silent(&regs, false);
    assert_eq!(jacks.round(&mut hda), Round::Ran(None));
    assert_eq!(jacks.failed(), 0);
    // Two more are not yet three in a row.
    silent(&regs, true);
    for failed in 1..JACK_TRIES {
        assert!(matches!(jacks.round(&mut hda), Round::Failed(_)));
        assert_eq!(jacks.failed(), failed);
    }
    assert_ne!(regs.read32(GCTL) & GCTL_UNSOL, 0, "not given up yet");
    // The third: given up. Kept for its jacks alone, the controller passes
    // on no more unsolicited responses and is stopped.
    assert!(matches!(
        jacks.round(&mut hda),
        Round::GaveUp {
            why: Error::NoResponse { nid: 0, .. },
            stopped: Some(Ok(())),
        }
    ));
    assert_eq!(regs.read32(GCTL) & GCTL_UNSOL, 0, "GCTL.UNSOL is off");
    assert_ne!(regs.read32(GCTL) & GCTL_CRST, 0, "still out of reset");
    assert!(!regs.state().unsolicited_from(0, 2 << 26), "dropped");
    assert_eq!(regs.read8(CORBCTL) & RING_RUN, 0);
    assert_eq!(regs.read32(CORBLBASE), 0);
    // Stopped for good: nothing restarts its rings.
    silent(&regs, false);
    assert_eq!(hda.restart_rings(), Ok(()));
    assert_eq!(regs.read8(CORBCTL) & RING_RUN, 0);
}

#[test]
fn giving_up_on_the_tones_controller_leaves_the_tone_playing() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, mut jacks) = serviced(&regs, true);
    let playing = hda.position();
    silent(&regs, true);
    for _ in 1..JACK_TRIES {
        assert!(matches!(jacks.round(&mut hda), Round::Failed(_)));
    }
    assert!(matches!(
        jacks.round(&mut hda),
        Round::GaveUp { stopped: None, .. }
    ));
    assert_eq!(regs.read32(GCTL) & GCTL_UNSOL, 0, "GCTL.UNSOL is off");
    assert!(!regs.state().unsolicited_from(0, 2 << 26), "dropped");
    assert_ne!(regs.read8(sd(4, SD_CTL0)) & SD_RUN, 0, "the stream runs");
    assert!(playing.is_some());
    assert_eq!(hda.position(), playing);
}

/// A restart that fails fails a round, however its start fails: the CORB
/// read pointer never leaving reset, the rings never running, or no CORB or
/// no RIRB size offered. The next restart takes the same page, so rounds
/// that alternate never take another from a host that frees none.
#[test]
fn a_ring_restart_that_fails_keeps_its_page() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, mut jacks) = serviced(&regs, false);
    let pages = hda.host_mut().memory.len();
    let base = regs.read32(CORBLBASE);
    assert_eq!(pages, 1, "the rings' page");
    // Each way to fail a start, set (true) or cleared, and its error.
    type Fail = fn(&mut State, bool);
    let starts: [(Fail, Error); 4] = [
        (
            |s, on| s.stuck = on.then_some(Stuck::CorbRp),
            Error::Timeout("the CORB read pointer to leave reset"),
        ),
        (
            |s, on| s.stuck = on.then_some(Stuck::RingsIdle),
            Error::Timeout("the rings to run"),
        ),
        (
            |s, on| s.corb_size = if on { 0x02 } else { 0x42 },
            Error::Unsupported("no CORB size"),
        ),
        (
            |s, on| s.rirb_size = on.then_some(0x02),
            Error::Unsupported("no RIRB size"),
        ),
    ];
    for (fail, why) in starts {
        for _ in 0..50 {
            silent(&regs, true);
            assert!(matches!(
                jacks.round(&mut hda),
                Round::Failed(Error::NoResponse { .. })
            ));
            silent(&regs, false);
            fail(&mut regs.state(), true);
            assert_eq!(jacks.round(&mut hda), Round::Failed(why));
            assert_eq!(regs.read32(CORBLBASE), 0, "stopped again");
            fail(&mut regs.state(), false);
            assert_eq!(jacks.round(&mut hda), Round::Ran(None));
            assert_eq!(regs.read32(CORBLBASE), base);
            assert_eq!(hda.host_mut().memory.len(), pages);
        }
    }
}

/// A controller that keeps an answer the codec gave too late, and writes it
/// before the next one after the rings restart, would put the round's
/// answers a command behind: the restart passes over what the RIRB holds,
/// but this controller writes the late answer only with the vendor's, which
/// the restart takes and fails the round on. The rings run on, and the
/// vendor's own answer is passed over in the window after it: the next
/// round's answers are its own.
#[test]
fn a_late_answer_held_across_a_restart_fails_the_round() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, mut jacks) = serviced(&regs, false);
    regs.state().holds_late = true;
    silent(&regs, true);
    assert!(matches!(
        jacks.round(&mut hda),
        Round::Failed(Error::NoResponse { nid: HP_PIN, .. })
    ));
    assert!(regs.state().late.is_some(), "the controller holds it");
    silent(&regs, false);
    assert_eq!(
        jacks.round(&mut hda),
        Round::Failed(Error::Codec(
            "after the rings restarted, the vendor read back is not the codec's"
        ))
    );
    // Not stopped: a stop would have a controller that holds answers hold
    // one more (PR 2148's review, r431).
    assert_ne!(regs.read8(CORBCTL) & RING_RUN, 0, "the rings run on");
    assert_eq!(jacks.round(&mut hda), Round::Ran(None));
    assert_eq!(jacks.failed(), 0);
    // Each answer is its own command's again: a plug is confirmed on the
    // round after the one that first read it.
    regs.state().codec.node(HP_PIN).sense = vec![true];
    assert_eq!(jacks.round(&mut hda), Round::Ran(None));
    assert_eq!(jacks.round(&mut hda), Round::Ran(Some(Route::Headphones)));
    let vendor = Verb::get_parameter(param::VENDOR_ID);
    assert_eq!(hda.command(0, vendor), Ok(0x10EC_0269));
    let nodes = Verb::get_parameter(param::NODE_COUNT);
    assert_eq!(hda.command(1, nodes), Ok(0x0002_0016));
}

/// How the codec answers a round's commands: in two link frames, past the
/// driver's 10 ms wait, never, or late but within the wait.
#[derive(Clone, Copy, Debug)]
enum Answers {
    InTime,
    TooLate,
    Never,
    Late,
}

/// The laptop's jacks serviced a round for each of `modes`, 250 ms apart,
/// each answer coming its mode's ticks after its command, over a controller
/// that keeps an answer that came while its RIRB was stopped and writes it
/// `keeps` ticks after the RIRB runs again (or drops it, `None`), and that,
/// `holds_late`, keeps the answer a silent codec gives and writes it before
/// the codec's next: each round, and whether one of its jack reads took
/// another command's answer. The restart's read-backs, of the vendor and
/// then the node count, are not jack reads: the vendor's may take a vendor's
/// answer the controller kept, which reads the same, and its own answer
/// then comes in the window after it and is passed over, or later, and the
/// node count's read takes it and fails the round.
fn rounds(keeps: Option<u64>, holds_late: bool, modes: &[Answers]) -> Vec<(Round, bool)> {
    let read_backs = [param::VENDOR_ID, param::NODE_COUNT].map(|p| Verb::get_parameter(p).bits());
    let regs = FakeRegs::new(laptop());
    let (mut hda, mut jacks) = serviced(&regs, false);
    {
        let mut s = regs.state();
        s.link.keeps = keeps;
        s.holds_late = holds_late;
    }
    let mut out = Vec::new();
    for &mode in modes {
        let before = {
            let mut s = regs.state();
            s.pass(250_000);
            s.codec.silent = matches!(mode, Answers::Never);
            s.link.delay = match mode {
                Answers::InTime => 40,
                Answers::TooLate => 15_000,
                Answers::Never => 0,
                Answers::Late => 6_000,
            };
            s.link.taken.len()
        };
        let round = jacks.round(&mut hda);
        let s = regs.state();
        let shifted = s.link.taken[before..].iter().any(|&(command, of)| {
            command != of && !read_backs.contains(&(s.link.words[&command] & 0x0FFF_FFFF))
        });
        drop(s);
        out.push((round, shifted));
        if matches!(round, Round::GaveUp { .. }) {
            break;
        }
    }
    out
}

/// PR 2148's review (r431): with an answer two link frames after its
/// command, the restart's read-back once took a kept answer, failed the
/// round and stopped the rings, so the vendor's own answer was kept in turn,
/// taken by the next restart, and the round after reported running with
/// every pin read a command late. No round that runs takes another's
/// answer now, over every three rounds of a codec answering in time, too
/// late, never or late, whether the controller writes a kept answer as the
/// RIRB runs again (H1), 20 µs after (H1+20), or drops it, and whether or
/// not it holds a silent codec's answer to write before the next. With the
/// laptop's one sensed pin, H1+20 once ran a round a command late: the kept
/// answer came 20 µs into the restart, after its first poll of the RIRB, and
/// was taken for the vendor's. So did a held vendor's answer (r440), its
/// own answer coming after the wait that follows the read-back.
#[test]
fn no_round_that_runs_takes_another_commands_answer() {
    use Answers::*;
    let modes = [InTime, TooLate, Never, Late];
    for holds_late in [false, true] {
        for keeps in [Some(0), Some(20), None] {
            for length in 1..=3 {
                for n in 0..4usize.pow(length) {
                    let seq: Vec<Answers> =
                        (0..length).map(|i| modes[n / 4usize.pow(i) % 4]).collect();
                    let out = rounds(keeps, holds_late, &seq);
                    assert!(
                        !out.iter()
                            .any(|&(round, shifted)| matches!(round, Round::Ran(_)) && shifted),
                        "kept {keeps:?}, holds_late {holds_late}, {seq:?}: {out:?}"
                    );
                }
            }
        }
    }
    // The review's shortest: the answer kept is passed over, the vendor's
    // comes in time, and the restart's round runs on answers of its own.
    let out = rounds(Some(0), false, &[TooLate, InTime, InTime]);
    assert!(matches!(
        out[0],
        (Round::Failed(Error::NoResponse { nid: HP_PIN, .. }), false)
    ));
    assert_eq!(out[1..], [(Round::Ran(None), false); 2]);
    // H1+20's shortest: the vendor's answer kept from the second round comes
    // in the wait before the read back and is passed over, so the read back,
    // too late itself, fails the round (the third in a row) where it once ran
    // it a command late.
    let out = rounds(Some(20), false, &[Never, TooLate, TooLate]);
    assert!(matches!(
        out[2],
        (
            Round::GaveUp {
                why: Error::NoResponse { nid: 0, .. },
                ..
            },
            false
        )
    ));
    // r440's shortest: a controller that holds a silent codec's answer keeps
    // the vendor's from the second round's restart and writes it as the
    // third's reads the vendor back, which takes it and matches. The
    // vendor's own answer, 15 ms late, misses the wait after and once was
    // taken by the round's pin read; now the node count's read back takes it
    // and fails the round, the third in a row.
    let gave_up = Round::GaveUp {
        why: Error::Codec(NOT_THE_NODES),
        stopped: Some(Ok(())),
    };
    for keeps in [Some(0), Some(20), None] {
        let out = rounds(keeps, true, &[Never, Never, TooLate]);
        assert_eq!(out.len(), 3);
        assert_eq!(out[2], (gave_up, false), "kept {keeps:?}");
    }
}

/// The wait after the restart's read-back runs whether the vendor matches or
/// not (PR 2148's range check, rc301). A controller that holds a silent
/// codec's answer keeps the read-back's that went unanswered on the second
/// round, and writes it as the third's read-back is sent: the read-back
/// takes it, and it matches. The read-back's own answer comes 6 ms later, in
/// that wait, and is passed over there: without the wait, or with it only
/// on a mismatch, the node count's read back would take it and fail the
/// round.
#[test]
fn the_read_backs_own_answer_is_passed_over_when_the_vendor_matches() {
    use Answers::*;
    let sense = Verb::get_pin_sense().bits();
    let read_back = Verb::get_parameter(param::VENDOR_ID).bits();
    let gone = |nid, verb| Round::Failed(Error::NoResponse { nid, verb });
    assert_eq!(
        rounds(None, true, &[Never, Never, Late]),
        [
            (gone(HP_PIN, sense), false),
            (gone(0, read_back), false),
            (Round::Ran(None), false),
        ]
    );
}

/// The node count's read back fails a restart on the vendor's own answer,
/// when the vendor's read took one held from the restart before: the
/// controller holds a silent codec's answer and writes it as the next
/// restart reads the vendor back, and the vendor's own answer, 15 ms late,
/// comes after the wait that follows. The rings run on, and the next
/// round's answers are its own (r440).
#[test]
fn a_vendors_answer_held_from_the_last_restart_fails_the_node_count() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, mut jacks) = serviced(&regs, false);
    regs.state().holds_late = true;
    silent(&regs, true);
    let sense = Verb::get_pin_sense();
    assert!(hda.command(HP_PIN, sense).is_err());
    let vendor = Verb::get_parameter(param::VENDOR_ID).bits();
    assert_eq!(
        hda.restart_rings(),
        Err(Error::NoResponse {
            nid: 0,
            verb: vendor
        })
    );
    assert_eq!(regs.state().late.map(|(_, v)| v), Some(0x10EC_0269));
    silent(&regs, false);
    regs.state().link.delay = 15_000;
    assert_eq!(hda.restart_rings(), Err(Error::Codec(NOT_THE_NODES)));
    assert_ne!(regs.read8(CORBCTL) & RING_RUN, 0, "the rings run on");
    {
        let mut s = regs.state();
        s.pass(250_000);
        s.link.delay = 40;
        s.codec.node(HP_PIN).sense = vec![true];
    }
    assert_eq!(jacks.round(&mut hda), Round::Ran(None));
    assert_eq!(jacks.round(&mut hda), Round::Ran(Some(Route::Headphones)));
}

/// A codec too late every other round runs every other round, as it did
/// before the read-back: the read-back once failed the round after each
/// late one too, so the jacks were given up on the third (r431).
#[test]
fn a_codec_too_late_every_other_round_is_not_given_up() {
    use Answers::*;
    let out = rounds(Some(0), false, &[TooLate, InTime].repeat(3));
    assert_eq!(out.len(), 6);
    for (i, &(round, shifted)) in out.iter().enumerate() {
        match i % 2 {
            0 => assert!(matches!(round, Round::Failed(_)), "{i}: {round:?}"),
            _ => assert_eq!((round, shifted), (Round::Ran(None), false), "{i}"),
        }
    }
}
