//! The Control bits the IVHD asks for, and when the rings have stopped.

use amdvi::regs::{control, status};

#[test]
fn coherent_is_always_set_whatever_the_ivhd_flags() {
    assert_eq!(control::from_ivhd(0), control::COHERENT);
    // Flags bits 7:4 report features and set nothing, Coherent (bit 5) included.
    assert_eq!(control::from_ivhd(0xf0), control::COHERENT);
}

#[test]
fn the_ivhd_flags_low_nibble_becomes_control_bits_1_8_9_and_11() {
    assert_eq!(
        control::from_ivhd(1),
        control::HT_TUN_EN | control::COHERENT
    );
    assert_eq!(control::from_ivhd(1 << 1), 1 << 8 | control::COHERENT);
    assert_eq!(control::from_ivhd(1 << 2), 1 << 9 | control::COHERENT);
    assert_eq!(control::from_ivhd(1 << 3), 1 << 11 | control::COHERENT);
    assert_eq!(control::from_ivhd(0xff), 1 << 1 | 0b1111 << 8);
    // None of them turns the IOMMU or a ring on.
    let on = control::IOMMU_EN | control::CMD_BUF_EN | control::EVENT_LOG_EN;
    assert_eq!(control::from_ivhd(0xff) & on, 0);
}

#[test]
fn the_rings_have_stopped_only_when_both_run_bits_read_0() {
    assert!(status::stopped(0));
    assert!(status::stopped(
        status::EVENT_OVERFLOW | status::COM_WAIT_INT
    ));
    assert!(!status::stopped(status::CMD_BUF_RUN));
    assert!(!status::stopped(status::EVENT_LOG_RUN));
    assert!(!status::stopped(0x18));
}
