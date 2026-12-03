//! The component host's settings, from its program arguments.

use alloc::format;
use alloc::string::{String, ToString};
use kabi::live::valid_label;

/// The bare plan word that runs a line's version as an agent (row P3).
pub const AGENT_WORD: &str = "agent";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The version to start when the ledger has none.
    pub version: String,
    /// The version started instead when that one cannot be fetched, staged or
    /// started.
    pub fallback: Option<String>,
    /// Requests a candidate must answer before it can be committed.
    pub probation_calls: u64,
    /// Time a candidate must spend on probation before it can be committed. 0 means
    /// calls alone end it, which makes runs repeatable whatever the machine's speed.
    pub probation_ms: u64,
    /// How often a candidate's health is checked while no requests come.
    pub health_ms: u64,
    /// Fuel for one request.
    pub fuel_call: u64,
    /// Fuel for every other call.
    pub fuel_life: u64,
    /// Linear memory per instance.
    pub memory_kib: u64,
    /// Unused time before the app naps (P3 task 12b); 0 never naps.
    pub nap_ms: u64,
    /// Kept running by the user's switch (`keep=1`, which the supervisor adds):
    /// it never naps until `ctl keep-running off`.
    pub keep_running: bool,
}

impl Settings {
    pub const DEFAULT: Settings = Settings {
        version: String::new(),
        fallback: None,
        probation_calls: 16,
        probation_ms: 30_000,
        health_ms: 1000,
        fuel_call: 5_000_000,
        fuel_life: 20_000_000,
        memory_kib: 2048,
        nap_ms: 120_000,
        keep_running: false,
    };

    /// Reads `key=value` words. `version` is required; `restart`, which the
    /// supervisor adds, is ignored, and so is the bare word [`AGENT_WORD`],
    /// which runs the version as an agent (comphost's agent mode, row P3);
    /// anything else unknown is refused.
    pub fn parse(args: &str) -> Result<Self, String> {
        let mut settings = Self::DEFAULT;
        for word in args.split_whitespace().filter(|w| *w != AGENT_WORD) {
            let (key, value) = word
                .split_once('=')
                .ok_or_else(|| format!("expected key=value, got {word:?}"))?;
            let number = |min: u64, max: u64| {
                value
                    .parse::<u64>()
                    .ok()
                    .filter(|n| (min..=max).contains(n))
                    .ok_or_else(|| format!("{key} must be {min} to {max}, got {value:?}"))
            };
            match key {
                "version" if valid_label(value) => settings.version = value.to_string(),
                "version" => return Err(format!("bad version label {value:?}")),
                "fallback" if valid_label(value) => settings.fallback = Some(value.to_string()),
                "fallback" => return Err(format!("bad fallback label {value:?}")),
                "probation_calls" => settings.probation_calls = number(0, 1000)?,
                "probation_ms" => settings.probation_ms = number(0, 600_000)?,
                "health_ms" => settings.health_ms = number(10, 60_000)?,
                "fuel_call" => settings.fuel_call = number(1, 10_000_000_000)?,
                "fuel_life" => settings.fuel_life = number(1, 10_000_000_000)?,
                "memory_kib" => settings.memory_kib = number(64, 16 * 1024)?,
                "nap_ms" => settings.nap_ms = number(0, 86_400_000)?,
                "keep" => settings.keep_running = number(0, 1)? == 1,
                "restart" => {}
                // The app's ceiling (P5 task 13): comphost reads it itself.
                "netdest" => {}
                other => return Err(format!("unknown setting {other:?}")),
            }
        }
        if settings.version.is_empty() {
            return Err("no version= setting".into());
        }
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row P3: comphost's agent mode's word parses, and only that word.
    #[test]
    fn the_agent_word_parses_and_nothing_like_it() {
        let settings = Settings::parse("restart=0 version=p-0a1b2c3d4e5f agent").unwrap();
        assert_eq!(settings.version, "p-0a1b2c3d4e5f");
        for bad in ["version=1 agents", "version=1 agent=pkg", "version=1 Agent"] {
            assert!(Settings::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_plan_arguments_parse_with_defaults_for_the_rest() {
        let settings =
            Settings::parse("restart=2 version=1 probation_calls=3 probation_ms=0").unwrap();
        assert_eq!(settings.version, "1");
        assert_eq!((settings.probation_calls, settings.probation_ms), (3, 0));
        assert_eq!(settings.fuel_call, Settings::DEFAULT.fuel_call);
        assert_eq!(Settings::parse("version=2").unwrap().probation_calls, 16);
        let settings = Settings::parse("version=c-0123456789ab fallback=2").unwrap();
        assert_eq!(settings.fallback.as_deref(), Some("2"));
        assert_eq!(Settings::parse("version=2").unwrap().fallback, None);
        assert_eq!(Settings::parse("version=2").unwrap().nap_ms, 120_000);
        assert_eq!(Settings::parse("version=2 nap_ms=0").unwrap().nap_ms, 0);
    }

    #[test]
    fn keep_comes_from_the_supervisor_as_0_or_1() {
        assert!(!Settings::parse("version=2").unwrap().keep_running);
        assert!(
            Settings::parse("restart=1 version=2 keep=1")
                .unwrap()
                .keep_running
        );
        assert!(!Settings::parse("version=2 keep=0").unwrap().keep_running);
        assert!(Settings::parse("version=2 keep=yes").is_err());
        assert!(Settings::parse("version=2 keep=2").is_err());
    }

    #[test]
    fn missing_bad_or_unknown_settings_are_refused() {
        for bad in [
            "",
            "probation_calls=3",
            "version=Two",
            "version=1 memory_kib=1",
            "version=1 fuel_call=0",
            "version=1 colour=blue",
            "version=1 loose",
            "version=1 fallback=../2",
        ] {
            assert!(Settings::parse(bad).is_err(), "{bad}");
        }
    }
}
