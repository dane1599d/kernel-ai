//! The driver over a fake controller and codec. The fake controller keeps a
//! register file, runs the CORB into the codec when CORBWP moves, writes the
//! RIRB, and when a stream runs reads its BDL and buffer as a device would.
//! DMA memory gets device addresses of its own (above 4 GiB unless a test
//! says otherwise), which the fake controller maps back as an IOMMU would.
//! The hostile tests are in `tests/hostile.rs`.

use core::ptr::NonNull;
use std::boxed::Box;
use std::vec;
use std::vec::Vec;

use devkit::{DmaError, Mmio, Zone};

use crate::graph::{self, Codec};
use crate::regs::*;
use crate::verb::{Kind, Verb, param};
use crate::{Controller, Error, Regs};

mod fake;
mod harness;
mod hostile;

pub use fake::*;

/// A PC codec's shape: two DACs, mixers and a selector between them and the
/// pins, a line out, a speaker, headphones with EAPD, a pin wired to nothing,
/// an input pin and a digital pin; widgets 0x02 to 0x1F.
fn pc_codec() -> FakeCodec {
    let mut c = FakeCodec::default();
    c.node(0).params.extend([
        (param::VENDOR_ID, 0x10EC_0897),
        (param::NODE_COUNT, 0x0001_0001),
    ]);
    c.node(1).params.extend([
        (param::FUNCTION_GROUP_TYPE, 0x01),
        (param::NODE_COUNT, 0x0002_001E),
        (param::OUT_AMP_CAP, 0x8005_3F3F),
        (param::IN_AMP_CAP, 0x8005_1F17),
    ]);
    c.widget(0x02, DAC | STEREO | OUT_AMP | POWER);
    c.widget(0x03, DAC | STEREO | OUT_AMP);
    c.widget(0x06, DAC | STEREO | DIGITAL);
    // Mixer 0x0C takes DAC 2 and input pin 0x18's path; 0x0D takes DAC 3.
    c.widget(0x0C, MIXER | STEREO | IN_AMP | CONN_LIST).conns = vec![0x02, 0x18];
    c.widget(0x0D, MIXER | STEREO | IN_AMP | AMP_OVERRIDE | CONN_LIST)
        .conns = vec![0x03];
    c.node(0x0D)
        .params
        .insert(param::IN_AMP_CAP, 0x8000_0000 | 0x11);
    // Selector 0x0F picks the input pin (0) or DAC 3 (1).
    c.widget(0x0F, SELECTOR | STEREO | OUT_AMP | CONN_LIST)
        .conns = vec![0x18, 0x03];
    let line = c.widget(0x14, PIN | STEREO | OUT_AMP | CONN_LIST);
    line.params.insert(param::PIN_CAP, PIN_OUT);
    line.config = LINE_OUT;
    line.conns = vec![0x0F];
    let speaker = c.widget(0x15, PIN | STEREO | OUT_AMP | CONN_LIST);
    speaker.params.insert(param::PIN_CAP, PIN_OUT | PIN_EAPD);
    speaker.config = SPEAKER;
    speaker.conns = vec![0x0D, 0x0C];
    let hp = c.widget(0x16, PIN | STEREO | OUT_AMP | CONN_LIST | POWER);
    hp.params
        .insert(param::PIN_CAP, PIN_OUT | PIN_HP | PIN_EAPD);
    hp.config = HEADPHONES;
    hp.conns = vec![0x0C, 0x0D];
    // Wired to nothing, though it could reach DAC 2 directly.
    let unwired = c.widget(0x17, PIN | STEREO | CONN_LIST);
    unwired.params.insert(param::PIN_CAP, PIN_OUT);
    unwired.config = NOTHING;
    unwired.conns = vec![0x02];
    let input = c.widget(0x18, PIN | STEREO);
    input.params.insert(param::PIN_CAP, PIN_IN);
    input.config = LINE_IN;
    // A digital (S/PDIF) pin to the digital converter is passed over.
    let spdif = c.widget(0x1E, PIN | DIGITAL | CONN_LIST);
    spdif.params.insert(param::PIN_CAP, PIN_OUT);
    spdif.config = LINE_OUT;
    spdif.conns = vec![0x06];
    c
}

fn nids(path: &graph::Path) -> Vec<u8> {
    path.hops().iter().map(|h| h.nid).collect()
}

fn le16(bytes: &[u8], frame: usize) -> i16 {
    i16::from_le_bytes([bytes[frame * 4], bytes[frame * 4 + 1]])
}

/// CI run 46184216351: QEMU's ICH6 answered the first command and then held
/// the CORB at RINTCNT's count, waiting for a RINTFL it never set with
/// RIRBCTL's RINTCTL off. The driver turns RINTCTL on and clears RINTFL
/// after every response, so the whole walk is answered; the fake stalls as
/// QEMU does, which this test checks first.
#[test]
fn every_command_is_answered_past_rintcnt() {
    let regs = FakeRegs::new(qemu_duplex());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    hda.open().unwrap();
    let s = regs.state();
    assert!(
        s.writes
            .contains(&(RIRBCTL, u64::from(RING_RUN | RIRBCTL_RINTCTL))),
        "RIRBCTL with RINTCTL"
    );
    assert_eq!(s.get(RINTCNT, 2), 1);
    assert!(s.commands > 20, "{} commands", s.commands);
    drop(s);

    // With RINTCTL turned off, the fake answers once more and then stalls,
    // as QEMU did.
    regs.write8(RIRBCTL, RING_RUN);
    assert!(
        hda.command(0, Verb::get_parameter(param::VENDOR_ID))
            .is_ok()
    );
    assert_eq!(
        hda.command(0, Verb::get_parameter(param::NODE_COUNT)),
        Err(Error::NoResponse {
            nid: 0,
            verb: 0xF0004
        })
    );
}

#[test]
fn the_tone_plays_on_qemus_hda_duplex() {
    let regs = FakeRegs::new(qemu_duplex());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    let playing = hda.play_tone().unwrap();
    assert_eq!(playing.opened.version, (1, 0));
    assert_eq!(
        (
            playing.opened.codecs,
            playing.opened.codec,
            playing.opened.vendor
        ),
        (1, 0, 0x1AF4_0022)
    );
    assert_eq!(
        (
            playing.opened.group.nid,
            playing.opened.group.first,
            playing.opened.group.count
        ),
        (1, 2, 4)
    );
    assert_eq!(nids(&playing.opened.path), [3, 2], "pin 3 to DAC 2");
    assert_eq!(playing.opened.path.hops()[0].kind, Kind::Pin);
    // ICH6's four input streams come first: the first output stream is 4.
    assert_eq!((playing.tone.stream, playing.tone.buffer), (4, 8192));
    let s = regs.state();
    let c = &s.codec;
    assert!(c.sent(1, Verb::set_power_state(0)));
    assert!(c.sent(3, Verb::set_pin_control(0x40)));
    assert!(
        c.sent(2, Verb::set_amp(true, 0, false, 0x4A)),
        "DAC unmuted at 0 dB"
    );
    assert!(c.sent(2, Verb::set_converter_format(0x0011)));
    assert!(c.sent(2, Verb::set_stream_channel(1, 0)));
    assert!(!selected(c, 3), "one input, no select");
    let (fmt, tag, bytes) = s.played.clone().expect("the stream ran");
    assert_eq!((fmt, tag), (0x0011, 1));
    assert_eq!(bytes.len(), 8192);
    assert_eq!(le16(&bytes, 0), crate::stream::TONE_LEVEL);
    assert_eq!(le16(&bytes, 64), -crate::stream::TONE_LEVEL);
    assert!(bytes.iter().any(|&b| b != 0), "not silence");
    assert_eq!(s.get(sd(4, SD_CBL), 4), 8192);
    assert_eq!(s.get(sd(4, SD_LVI), 2), 1);
    drop(s);
    assert_eq!(hda.position(), Some(4096), "the position moved");
    hda.stop().unwrap();
    assert_eq!(regs.read8(sd(4, SD_CTL0)) & SD_RUN, 0);
    assert_eq!(hda.position(), None);
}

/// Whether a set-connection-select (0x701) was sent to `nid`.
fn selected(c: &FakeCodec, nid: u8) -> bool {
    c.sets
        .iter()
        .any(|&(n, bits)| n == nid && bits >> 8 == 0x701)
}

#[test]
fn a_line_out_through_a_selector_is_taken_first() {
    let mut c = pc_codec();
    let group = graph::audio_function_group(&mut c).unwrap();
    assert_eq!((group.nid, group.first, group.count), (1, 2, 0x1E));
    let path = graph::output_path(&mut c, &group).unwrap();
    // Line out 0x14 -> selector 0x0F (input 1 of its list) -> DAC 3.
    assert_eq!(nids(&path), [0x14, 0x0F, 0x03]);
    assert_eq!(path.hops()[1].kind, Kind::Selector);
    assert_eq!((path.hops()[1].input, path.hops()[1].inputs), (1, 2));
    assert_eq!(path.device, crate::verb::Device::LineOut);

    // On the controller, the selector is set to input 1 and its output amp
    // unmuted at the function group's 0 dB (0x3F).
    let regs = FakeRegs::new(pc_codec());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    let playing = hda.play_tone().unwrap();
    assert_eq!(nids(&playing.opened.path), [0x14, 0x0F, 0x03]);
    let s = regs.state();
    assert!(s.codec.sent(0x0F, Verb::set_connection_select(1)));
    assert!(s.codec.sent(0x0F, Verb::set_amp(true, 0, false, 0x3F)));
    assert!(s.codec.sent(0x14, Verb::set_pin_control(0x40)));
    assert!(!selected(&s.codec, 0x14), "the pin has one input");
    assert!(s.codec.sent(0x03, Verb::set_stream_channel(1, 0)));
}

#[test]
fn without_a_line_out_the_speaker_then_the_headphones() {
    let mut c = pc_codec();
    c.node(0x14).config = NOTHING;
    let group = graph::audio_function_group(&mut c).unwrap();
    let path = graph::output_path(&mut c, &group).unwrap();
    // Speaker 0x15: its list is [0x0D, 0x0C]; both reach a DAC in two hops,
    // and the first found, 0x0D, wins.
    assert_eq!(nids(&path), [0x15, 0x0D, 0x03]);
    assert_eq!((path.hops()[0].input, path.hops()[0].inputs), (0, 2));

    let regs = FakeRegs::new(c.clone());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    hda.play_tone().unwrap();
    {
        let s = regs.state();
        let c = &s.codec;
        assert!(
            c.sent(0x15, Verb::set_connection_select(0)),
            "the pin picks 0x0D"
        );
        // Mixer 0x0D's own input amp caps: 0 dB at 0x11.
        assert!(c.sent(0x0D, Verb::set_amp(false, 0, false, 0x11)));
        assert!(c.sent(0x15, Verb::set_eapd(crate::verb::EAPD)));
        assert!(
            c.sent(0x15, Verb::set_pin_control(0x40)),
            "no HP amp on a speaker"
        );
    }

    c.node(0x15).config = NOTHING;
    let regs = FakeRegs::new(c);
    let mut hda = Controller::new(FakeHost::default(), &regs);
    let playing = hda.play_tone().unwrap();
    assert_eq!(nids(&playing.opened.path), [0x16, 0x0C, 0x02]);
    let s = regs.state();
    let c = &s.codec;
    assert!(c.sent(0x16, Verb::set_pin_control(0xC0)), "out and HP amp");
    assert!(c.sent(0x16, Verb::set_eapd(crate::verb::EAPD)));
    assert!(
        c.sent(0x16, Verb::set_power_state(0)),
        "it has power control"
    );
    assert!(c.sent(0x02, Verb::set_power_state(0)));
    // Mixer 0x0C's input 0 unmuted at the group's input 0 dB (0x17).
    assert!(c.sent(0x0C, Verb::set_amp(false, 0, false, 0x17)));
    assert!(!selected(c, 0x0C), "a mixer sums, it does not select");
}

#[test]
fn no_connected_analogue_output_is_no_path() {
    let mut c = pc_codec();
    for pin in [0x14, 0x15, 0x16] {
        c.node(pin).config = NOTHING;
    }
    let group = graph::audio_function_group(&mut c).unwrap();
    // Left: 0x17 wired to nothing, 0x18 input only, 0x1E digital.
    assert_eq!(graph::output_path(&mut c, &group), Err(Error::NoOutputPath));
    // A codec with only a modem group has no audio group.
    let mut modem = FakeCodec::default();
    modem.node(0).params.insert(param::NODE_COUNT, 0x0001_0001);
    modem
        .node(1)
        .params
        .insert(param::FUNCTION_GROUP_TYPE, 0x02);
    assert_eq!(
        graph::audio_function_group(&mut modem),
        Err(Error::NoAudioFunctionGroup)
    );
}

#[test]
fn a_cycle_or_a_long_chain_ends_the_walk() {
    // Pin 2 -> mixer 3 <-> mixer 4, and mixer 4 -> a chain of selectors
    // 5..=12 that ends at DAC 13, too far for MAX_PATH (8).
    let mut c = FakeCodec::default();
    c.node(0).params.insert(param::NODE_COUNT, 0x0001_0001);
    c.node(1).params.extend([
        (param::FUNCTION_GROUP_TYPE, 1),
        (param::NODE_COUNT, 0x0002_0010),
    ]);
    let pin = c.widget(2, PIN | CONN_LIST);
    pin.params.insert(param::PIN_CAP, PIN_OUT);
    pin.config = LINE_OUT;
    pin.conns = vec![3];
    c.widget(3, MIXER | CONN_LIST).conns = vec![4];
    c.widget(4, MIXER | CONN_LIST).conns = vec![3, 5];
    for n in 5..=12u8 {
        c.widget(n, SELECTOR | CONN_LIST).conns = vec![u16::from(n) + 1];
    }
    c.widget(13, DAC);
    let group = graph::audio_function_group(&mut c).unwrap();
    assert_eq!(graph::output_path(&mut c, &group), Err(Error::NoOutputPath));
    // Cut the chain at 8 and the DAC is in reach: exactly MAX_PATH hops.
    c.node(8).conns = vec![13];
    let path = graph::output_path(&mut c, &group).unwrap();
    assert_eq!(nids(&path), [2, 3, 4, 5, 6, 7, 8, 13]);
    assert_eq!(path.hops().len(), crate::graph::MAX_PATH);
}

#[test]
fn connection_lists_read_short_long_and_ranges() {
    let mut c = FakeCodec::default();
    // Short form, six entries over two responses: 2, 3, then 5 to 8 as a
    // range ending at 8 (0x88), then 0x20.
    c.node(9).conns = vec![2, 3, 5, 0x88, 0x20];
    let list = graph::connections(&mut c, 9).unwrap();
    assert_eq!(list.as_slice(), [2, 3, 5, 6, 7, 8, 0x20]);
    // Long form, two per response.
    let n = c.node(10);
    n.long = true;
    n.conns = vec![0x14, 0x15, 0x8018];
    let list = graph::connections(&mut c, 10).unwrap();
    assert_eq!(list.as_slice(), [0x14, 0x15, 0x16, 0x17, 0x18]);
    // A range first, a range backwards, a node past 255, a list past 32.
    c.node(11).conns = vec![0x85];
    assert!(matches!(
        graph::connections(&mut c, 11),
        Err(Error::Codec(_))
    ));
    c.node(11).conns = vec![9, 0x85];
    assert!(matches!(
        graph::connections(&mut c, 11),
        Err(Error::Codec(_))
    ));
    let n = c.node(12);
    n.long = true;
    n.conns = vec![0x0100];
    assert!(matches!(
        graph::connections(&mut c, 12),
        Err(Error::Codec(_))
    ));
    // 1, then 2 to 32: exactly 32.
    c.node(13).conns = vec![1, 0xA0];
    assert_eq!(graph::connections(&mut c, 13).unwrap().as_slice().len(), 32);
    c.node(13).conns = vec![1, 0xA1];
    assert!(matches!(
        graph::connections(&mut c, 13),
        Err(Error::Codec(_))
    ));
}

#[test]
fn a_codec_at_another_address_and_unsolicited_responses() {
    let regs = FakeRegs::new(qemu_duplex());
    {
        let mut s = regs.state();
        s.present = 0b100;
        s.address = 2;
        s.unsolicited = true;
        s.sticky_rp_reset = false;
    }
    let mut hda = Controller::new(FakeHost::default(), &regs);
    let playing = hda.play_tone().unwrap();
    assert_eq!((playing.opened.codecs, playing.opened.codec), (0b100, 2));
    assert_eq!(nids(&playing.opened.path), [3, 2]);
    // STATESTS was cleared after it was read.
    assert_eq!(regs.read16(STATESTS), 0);
}

#[test]
fn a_small_corb_wraps() {
    // A controller with 16-entry rings only: the walk sends far more than 16
    // commands, so both rings wrap many times.
    let regs = FakeRegs::new(pc_codec());
    regs.state().corb_size = 0x20;
    let mut hda = Controller::new(FakeHost::default(), &regs);
    let playing = hda.play_tone().unwrap();
    assert_eq!(nids(&playing.opened.path), [0x14, 0x0F, 0x03]);
    assert!(regs.state().commands > 3 * 16, "{}", regs.state().commands);
    assert_eq!(regs.read8(CORBSIZE) & 3, 1);
}

#[test]
fn what_stops_the_bring_up_is_named() {
    // No codec answers the reset.
    let regs = FakeRegs::new(qemu_duplex());
    regs.state().present = 0;
    assert_eq!(
        Controller::new(FakeHost::default(), &regs).play_tone(),
        Err(Error::NoCodec)
    );
    // The codec is there but never answers.
    let mut silent = qemu_duplex();
    silent.silent = true;
    let regs = FakeRegs::new(silent);
    assert_eq!(
        Controller::new(FakeHost::default(), &regs).play_tone(),
        Err(Error::NoResponse {
            nid: 0,
            verb: 0xF0000
        })
    );
    // No output stream.
    let regs = FakeRegs::new(qemu_duplex());
    regs.state().put(GCAP, 2, 0x0401);
    assert_eq!(
        Controller::new(FakeHost::default(), &regs).play_tone(),
        Err(Error::NoOutputStream)
    );
    // No ring size.
    let regs = FakeRegs::new(qemu_duplex());
    regs.state().corb_size = 0;
    assert_eq!(
        Controller::new(FakeHost::default(), &regs).play_tone(),
        Err(Error::Unsupported("no CORB size"))
    );
    // A command before the rings run.
    let regs = FakeRegs::new(qemu_duplex());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    assert!(matches!(
        hda.command(0, Verb::get_parameter(0)),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn a_32_bit_controller_gets_memory_below_4_gib() {
    // Without 64OK, memory comes from Below4G; memory above 4 GiB is refused
    // rather than its address truncated.
    let regs = FakeRegs::new(qemu_duplex());
    regs.state().put(GCAP, 2, 0x4400);
    let mut hda = Controller::new(FakeHost::default(), &regs);
    assert_eq!(hda.play_tone(), Err(Error::Dma(DmaError::OutOfRange)));
    assert_eq!(hda.host_mut().zones, [Zone::Below4G]);
    // Memory a 32-bit controller reaches plays.
    let regs = FakeRegs::new(qemu_duplex());
    regs.state().put(GCAP, 2, 0x4400);
    let mut hda = Controller::new(FakeHost::at(0x8000_0000), &regs);
    hda.play_tone().unwrap();
    assert_eq!(hda.host_mut().zones, [Zone::Below4G, Zone::Below4G]);
    // With 64OK, from anywhere: the rings, then the buffer, above 4 GiB.
    let regs = FakeRegs::new(qemu_duplex());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    hda.play_tone().unwrap();
    assert_eq!(hda.host_mut().zones, [Zone::Any, Zone::Any]);
    assert!(regs.read32(CORBUBASE) >= (HIGH >> 32) as u32);
}

#[test]
fn dma_memory_is_checked_before_the_device_gets_it() {
    // Less than asked: the buffer's two pages come back as one.
    let regs = FakeRegs::new(qemu_duplex());
    let host = FakeHost {
        short: true,
        ..FakeHost::default()
    };
    let mut hda = Controller::new(host, &regs);
    // The rings ask for one page, which comes back empty: refused at once.
    assert_eq!(hda.play_tone(), Err(Error::Dma(DmaError::NoMemory)));
    // Not 128-byte aligned for the device.
    let regs = FakeRegs::new(qemu_duplex());
    let mut hda = Controller::new(FakeHost::at(HIGH + 64), &regs);
    assert_eq!(hda.play_tone(), Err(Error::Dma(DmaError::OutOfRange)));
    assert_eq!(regs.read8(CORBCTL), 0, "nothing was started");
}

/// A tone started after a command went unanswered and stopped the rings
/// fails, and starting it again takes no more memory: the buffer is taken
/// once and kept, as the rings' page is, where each try once lost its two
/// pages to a host that frees none (PR 2148's review, r431).
#[test]
fn a_tone_retried_after_the_rings_stopped_keeps_its_buffer() {
    let regs = FakeRegs::new(qemu_duplex());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    let opened = hda.open().unwrap();
    regs.state().codec.silent = true;
    let nodes = Verb::get_parameter(param::NODE_COUNT);
    assert!(matches!(
        hda.command(1, nodes),
        Err(Error::NoResponse { nid: 1, .. })
    ));
    for _ in 0..3 {
        assert_eq!(
            hda.start_tone(&opened),
            Err(Error::Unsupported("the rings are not running"))
        );
    }
    let pages = hda.host_mut().memory.len();
    assert_eq!(pages, 2, "the rings' page, and the buffer once");
    regs.state().codec.silent = false;
    hda.play_tone().unwrap();
    assert!(regs.state().played.is_some());
    assert_eq!(hda.host_mut().memory.len(), pages);
}

/// Each way a tone's start fails once its buffer is taken: the rings
/// stopped by a command that went unanswered, a format the stream cannot
/// take, and a stream that never runs. However the start ends, the buffer is
/// kept for the next, which plays from it: no try takes more memory from a
/// host that frees none (PR 2148's range check, rc301).
#[test]
fn every_failed_tone_start_keeps_its_buffer() {
    use crate::{Format, Opened, Tone};
    // Each way to fail a start, and its error.
    type Start = fn(&FakeRegs, &mut Controller<FakeHost, &FakeRegs>) -> Result<Tone, Error>;
    let starts: [(Start, Error); 3] = [
        (
            |regs, hda| {
                let opened = hda.open().unwrap();
                regs.state().codec.silent = true;
                let nodes = Verb::get_parameter(param::NODE_COUNT);
                assert!(hda.command(1, nodes).is_err());
                regs.state().codec.silent = false;
                hda.start_tone(&opened)
            },
            Error::Unsupported("the rings are not running"),
        ),
        (
            |_, hda| {
                let opened = hda.open().unwrap();
                let format = Format {
                    bits: 12,
                    ..opened.format
                };
                hda.start_tone(&Opened { format, ..opened })
            },
            Error::Unsupported("the stream format"),
        ),
        (
            |regs, hda| {
                regs.state().stuck = Some(Stuck::StreamIdle);
                let tone = hda.play_tone().map(|playing| playing.tone);
                regs.state().stuck = None;
                tone
            },
            Error::Timeout("the stream to run"),
        ),
    ];
    let regs = FakeRegs::new(qemu_duplex());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    for (start, why) in starts {
        for _ in 0..3 {
            assert_eq!(start(&regs, &mut hda), Err(why));
            let pages = hda.host_mut().memory.len();
            assert_eq!(pages, 2, "the rings' page, and the buffer once: {why:?}");
            regs.state().played = None;
            hda.play_tone().unwrap();
            assert!(regs.state().played.is_some());
            assert_eq!(hda.host_mut().memory.len(), pages, "{why:?}");
            hda.stop().unwrap();
        }
    }
}

#[test]
fn ring_sizes_and_stream_counts() {
    assert_eq!(ring_size(0x42), Some((2, 256)));
    assert_eq!(ring_size(0x22), Some((1, 16)));
    assert_eq!(ring_size(0x10), Some((0, 2)));
    assert_eq!(ring_size(0x70), Some((2, 256)), "the largest offered");
    assert_eq!(ring_size(0x02), None);
    assert_eq!(streams(0x4401), (4, 4, 0));
    assert_eq!(streams(0x3218 | 1), (2, 3, 3));
    assert_eq!(sd(4, SD_FMT), 0x112);
    assert_eq!(sd(0, SD_CTL0), 0x80);
}

/// The kernel's register window is a `devkit::Mmio`: its 8- and 16-bit
/// accesses land at the register's own offset.
#[test]
fn mmio_is_regs() {
    let mut file = Box::new([0u32; 0x40]);
    let base = NonNull::new(file.as_mut_ptr()).unwrap();
    // SAFETY: `file` outlives `mmio` and holds 0x100 bytes.
    let mmio = unsafe { Mmio::new(base, 0x100) };
    Regs::write8(&mmio, CORBCTL, RING_RUN);
    Regs::write16(&mmio, CORBRP, 0x1234);
    Regs::write8(&mmio, CORBSIZE, 2);
    assert_eq!(Regs::read16(&mmio, CORBRP), 0x1234);
    assert_eq!(Regs::read32(&mmio, CORBCTL), 0x0002_0002);
    assert_eq!(file[CORBRP as usize / 4], 0x1234_0000);
}

#[test]
fn open_is_silent_and_the_tone_can_interrupt() {
    let regs = FakeRegs::new(qemu_duplex());
    let mut hda = Controller::new(FakeHost::default(), &regs);
    assert_eq!(hda.output_stream(), Ok(4));
    let opened = hda.open().unwrap();
    assert_eq!(nids(&opened.path), [3, 2]);
    assert!(regs.state().played.is_none(), "no stream runs after open");
    assert_eq!(hda.position(), None);
    assert!(regs.state().codec.sent(2, Verb::set_stream_channel(1, 0)));

    hda.set_interrupts(true);
    let tone = hda.start_tone(&opened).unwrap();
    assert_eq!((tone.stream, tone.buffer), (4, 8192));
    assert_eq!(regs.state().ioc, [true, true]);
    assert_eq!(regs.read32(INTCTL), INTCTL_GIE | 1 << 4);
    assert_eq!(regs.read8(sd(4, SD_CTL0)), SD_RUN | SD_IOCE);
    hda.stop().unwrap();
    assert_eq!(regs.read32(INTCTL), 0);

    // Polled, the default: no IOC, no interrupt enables.
    let regs = FakeRegs::new(qemu_duplex());
    Controller::new(FakeHost::default(), &regs)
        .play_tone()
        .unwrap();
    assert_eq!(regs.state().ioc, [false, false]);
    assert_eq!(regs.read32(INTCTL), 0);
    assert_eq!(regs.read8(sd(4, SD_CTL0)), SD_RUN);
}
