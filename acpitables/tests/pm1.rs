//! The power button's SCI logic: a press only with its enable set, its status
//! always cleared, a storm bounded and reported once; and the SCI's route.

use acpitables::pm1::{
    GBL_STS, PCIEXP_WAKE_DIS, PWRBTN_EN, PWRBTN_STS, RTC_EN, STORM_LIMIT, STORM_WINDOW_NS, Sci,
    Step, TMR_EN, TMR_STS, WAK_STS, button_only,
};
use acpitables::{Override, Platform, Route};

const MS: u64 = 1_000_000;

#[test]
fn a_press_is_claimed_and_cleared() {
    let mut sci = Sci::new();
    let step = sci.on_sci(PWRBTN_STS, PWRBTN_EN, 5 * MS);
    let press = Step {
        clear: PWRBTN_STS,
        press: true,
        mask: false,
    };
    assert_eq!(step, press);
    assert!(sci.pressed());
    // Other status bits ride along; only PWRBTN_STS is written back.
    let mut sci = Sci::new();
    let step = sci.on_sci(PWRBTN_STS | WAK_STS | TMR_STS, PWRBTN_EN | TMR_EN, 0);
    assert_eq!(step, press);
}

#[test]
fn a_status_set_with_its_enable_clear_is_ignored_and_cleared() {
    let mut sci = Sci::new();
    for enable in [0, TMR_EN | RTC_EN, PCIEXP_WAKE_DIS] {
        let step = sci.on_sci(PWRBTN_STS, enable, 0);
        assert_eq!(step.clear, PWRBTN_STS);
        assert!(!step.press, "{enable:#x}");
    }
    assert!(!sci.pressed());
    // The enable set again: the next press counts.
    assert!(sci.on_sci(PWRBTN_STS, PWRBTN_EN, 1).press);
}

#[test]
fn only_the_first_press_starts_a_power_off() {
    let mut sci = Sci::new();
    assert!(sci.on_sci(PWRBTN_STS, PWRBTN_EN, 0).press);
    for at in 1..10 {
        let step = sci.on_sci(PWRBTN_STS, PWRBTN_EN, at * 100 * MS);
        assert_eq!(step.clear, PWRBTN_STS, "still cleared");
        assert!(!step.press);
        assert!(!step.mask);
    }
}

#[test]
fn an_sci_with_nothing_of_ours_clears_nothing() {
    let mut sci = Sci::new();
    let step = sci.on_sci(GBL_STS | TMR_STS, PWRBTN_EN, 0);
    assert_eq!(step, Step::default());
}

#[test]
fn a_storm_is_masked_once() {
    // Another source's status, which nothing here clears, keeps the
    // level-triggered SCI asserted: STORM_LIMIT in a window ask for the mask.
    let mut sci = Sci::new();
    let mut masks = 0;
    for n in 0..10 * STORM_LIMIT {
        let step = sci.on_sci(GBL_STS, PWRBTN_EN, u64::from(n));
        if step.mask {
            masks += 1;
            assert_eq!(n + 1, STORM_LIMIT, "on the limit's SCI");
        }
    }
    assert_eq!(masks, 1, "reported once");
    assert!(sci.masked());
    // A PWRBTN_STS that does not clear, after the press, is a storm too.
    let mut sci = Sci::new();
    assert!(sci.on_sci(PWRBTN_STS, PWRBTN_EN, 0).press);
    let masks = (0..2 * STORM_LIMIT)
        .filter(|&n| sci.on_sci(PWRBTN_STS, PWRBTN_EN, u64::from(n)).mask)
        .count();
    assert_eq!(masks, 1);
}

#[test]
fn spread_out_sci_is_no_storm() {
    // Under the limit in every window, for as long as it goes on.
    let mut sci = Sci::new();
    let gap = STORM_WINDOW_NS / u64::from(STORM_LIMIT - 1) + 1;
    for n in 0..20 * u64::from(STORM_LIMIT) {
        assert!(!sci.on_sci(GBL_STS, 0, n * gap).mask, "{n}");
    }
    assert!(!sci.masked());
    // A clock that goes back starts a new window instead of waiting it out.
    let mut sci = Sci::new();
    for _ in 0..STORM_LIMIT - 1 {
        sci.on_sci(0, 0, u64::MAX);
    }
    assert!(!sci.on_sci(0, 0, 0).mask);
}

#[test]
fn button_only_keeps_the_wake_disable_bit() {
    assert_eq!(button_only(0), PWRBTN_EN);
    assert_eq!(button_only(0xFFFF), PWRBTN_EN | PCIEXP_WAKE_DIS);
    assert_eq!(button_only(TMR_EN | RTC_EN), PWRBTN_EN);
}

fn with(overrides: &[Override]) -> Platform {
    Platform {
        overrides: overrides.to_vec(),
        ..Platform::default()
    }
}

#[test]
fn the_sci_is_level_and_active_low_unless_overridden() {
    let low_level = |gsi| Route {
        gsi,
        active_low: true,
        level_triggered: true,
    };
    assert_eq!(with(&[]).sci_route(9), low_level(9));
    // QEMU q35: IRQ 9 to GSI 9, level, active high.
    let q35 = Override {
        irq: 9,
        gsi: 9,
        flags: 0x000D,
    };
    let high_level = Route {
        gsi: 9,
        active_low: false,
        level_triggered: true,
    };
    assert_eq!(with(&[q35]).sci_route(9), high_level);
    // "Conforms" in either field is the SCI's own: level, low.
    let conforms = Override {
        irq: 9,
        gsi: 20,
        flags: 0,
    };
    assert_eq!(with(&[conforms]).sci_route(9), low_level(20));
    let edge_high = Override {
        flags: 0b0101,
        ..conforms
    };
    let route = with(&[edge_high]).sci_route(9);
    assert!(!route.active_low && !route.level_triggered);
    // An override for another IRQ, and an SCI_INT past 255, are not matched.
    assert_eq!(with(&[q35]).sci_route(10), low_level(10));
    let wide = Override { irq: 0x2C, ..q35 };
    assert_eq!(with(&[wide]).sci_route(0x12C), low_level(0x12C));
}
