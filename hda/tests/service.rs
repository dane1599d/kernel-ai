//! The jack service's rounds over the fake controller and codec: the count of
//! failed rounds, given up on the third in a row and started again by one
//! that runs; what giving up does to a controller kept for its jacks and to
//! one that plays the tone; a ring restart that fails, which keeps its page;
//! and a controller that holds a late answer across a restart.

#[path = "../src/tests/fake.rs"]
mod fake;

use fake::*;
use hda::regs::{CORBCTL, CORBLBASE, GCTL, GCTL_CRST, GCTL_UNSOL, RING_RUN, SD_CTL0, SD_RUN, sd};
use hda::verb::{Verb, param};
use hda::{Controller, Error, JACK_TRIES, JackService, Regs, Round, Route};

type Fake<'a> = Controller<FakeHost, &'a FakeRegs>;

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

/// A restart whose CORB read pointer never leaves reset fails a round; the
/// next restart takes the same page, so rounds that alternate never take
/// another from a host that frees none.
#[test]
fn a_ring_restart_that_fails_keeps_its_page() {
    let regs = FakeRegs::new(laptop());
    let (mut hda, mut jacks) = serviced(&regs, false);
    let pages = hda.host_mut().memory.len();
    let base = regs.read32(CORBLBASE);
    assert_eq!(pages, 1, "the rings' page");
    for _ in 0..50 {
        silent(&regs, true);
        assert!(matches!(
            jacks.round(&mut hda),
            Round::Failed(Error::NoResponse { .. })
        ));
        silent(&regs, false);
        regs.state().stuck = Some(Stuck::CorbRp);
        assert_eq!(
            jacks.round(&mut hda),
            Round::Failed(Error::Timeout("the CORB read pointer to leave reset"))
        );
        assert_eq!(regs.read32(CORBLBASE), 0, "stopped again");
        regs.state().stuck = None;
        assert_eq!(jacks.round(&mut hda), Round::Ran(None));
        assert_eq!(regs.read32(CORBLBASE), base);
        assert_eq!(hda.host_mut().memory.len(), pages);
    }
}

/// A controller that keeps an answer the codec gave too late, and writes it
/// before the next one after the rings restart, would put every later
/// answer a command behind: the restart reads the vendor, takes the late
/// answer for it, and fails the round; the next restart starts afresh.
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
    assert_eq!(regs.read8(CORBCTL) & RING_RUN, 0, "stopped again");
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
