//! An agent's manifest under random manifests and random calls (ADR 0013
//! section 6): the `actions` line is the ceiling the one door holds a packaged
//! agent to before any tier, so what it holds must be exactly what it names.
//!
//! - A manifest as [`Manifest::format`] writes it parses back to the same
//!   manifest, and is written the same again. (Not every text that parses is
//!   in that form: `model -` and a partial `model` line parse too.)
//! - A row is held only when an entry names it, as itself or as its group's,
//!   and only for the group's owner: a package's group never holds an OS row
//!   or another package's, an OS group never a package's.
//! - Whatever is held is allowed by name, and a row no entry names by name is
//!   never held.
//!
//! The generator is splitmix64 on a seed, so a failure names the seed.

use agentabi::{Owner, ROWS, Tier};
use kaiagent::{Manifest, Pattern};

const SEEDS: u64 = 400;
const CALLS: usize = 120;
/// Packages whose rows and groups the runs use; `notes-vault`'s rows start
/// with `notes_`, as `notes`'s do.
const PACKAGES: [&str; 4] = ["notes", "notes-vault", "mail", "photos"];
const VERBS: [&str; 4] = ["open", "list", "send", "vault_open"];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
}

/// The OS rows an agent may be granted: none an agent may never call.
fn os_rows() -> Vec<&'static str> {
    ROWS.iter()
        .filter(|row| row.min_tier != Tier::Never)
        .map(|row| row.name)
        .collect()
}

/// An OS group every row of which may be granted.
fn os_groups() -> Vec<&'static str> {
    let groups: Vec<&str> = ROWS
        .iter()
        .filter_map(|r| r.name.split('_').next())
        .collect();
    let mut ok: Vec<&str> = groups
        .into_iter()
        .filter(|g| {
            let rows: Vec<_> = ROWS
                .iter()
                .filter(|r| r.name == *g || r.name.starts_with(&format!("{g}_")))
                .collect();
            !rows.is_empty() && rows.iter().all(|r| r.min_tier != Tier::Never)
        })
        .collect();
    ok.sort_unstable();
    ok.dedup();
    ok
}

/// A package's row: `<package>_<verb>`, its `-` as `_`.
fn package_row(package: &str, verb: &str) -> String {
    format!("{}_{verb}", package.replace('-', "_"))
}

/// A random `actions` value whose entries do not overlap.
fn actions(rng: &mut Rng) -> String {
    let (rows, groups) = (os_rows(), os_groups());
    let mut entries: Vec<String> = Vec::new();
    for _ in 0..rng.below(8) {
        let entry = match rng.below(4) {
            0 => rng.pick(&rows).to_string(),
            1 => format!("{}_*", rng.pick(&groups)),
            2 => format!("{}_*", rng.pick(&PACKAGES).replace('-', "_")),
            _ => package_row(rng.pick(&PACKAGES), rng.pick(&VERBS)),
        };
        let overlaps = |a: &str, b: &str| {
            let under =
                |row: &str, group: &str| row == group || row.starts_with(&format!("{group}_"));
            match (a.strip_suffix("_*"), b.strip_suffix("_*")) {
                (Some(x), Some(y)) => x == y,
                (Some(g), None) => under(b, g),
                (None, Some(g)) => under(a, g),
                (None, None) => a == b,
            }
        };
        if !entries.iter().any(|e| overlaps(e, &entry)) {
            entries.push(entry);
        }
    }
    match entries.is_empty() {
        true => "-".into(),
        false => entries.join(" "),
    }
}

fn manifest_text(rng: &mut Rng) -> String {
    let class = *rng.pick(&["background", "interactive"]);
    let memory = *rng.pick(&["none", "read", "write", "read write"]);
    let tokens = 1 + rng.below(2_000_000);
    let kv = 1 + rng.below(2048);
    let pool = 1 + rng.below(512);
    format!(
        "kai-app 1\nid helper\nabi 1.0\nagent 1\nclass {class}\n\
         model tokens/day={tokens} kv={kv} pool={pool}m\nactions {}\n\
         memory {memory}\nnet none\n",
        actions(rng)
    )
}

/// A call to check against the ceiling: a row and whose it is.
fn call(rng: &mut Rng) -> (String, Owner) {
    match rng.below(3) {
        0 => {
            let row = rng.pick(&ROWS);
            (row.name.into(), row.owner)
        }
        1 => {
            let package = *rng.pick(&PACKAGES);
            (package_row(package, rng.pick(&VERBS)), Owner::App(package))
        }
        // An OS row's name claimed by a package, or a package row by the shell.
        _ => match rng.below(2) {
            0 => (rng.pick(&ROWS).name.into(), Owner::App(rng.pick(&PACKAGES))),
            _ => (package_row(rng.pick(&PACKAGES), "open"), Owner::Shell),
        },
    }
}

/// The model of one entry's hold: the entry names the row, and its group, if
/// any, is the row owner's.
fn model_holds(pattern: &Pattern, row: &str, owner: &Owner) -> bool {
    match pattern {
        Pattern::Row(name) => name == row,
        Pattern::Group(group) => {
            let named = row == group || row.starts_with(&format!("{group}_"));
            let os = agentabi::is_reserved(group.split('_').next().unwrap_or(group));
            named
                && match owner {
                    Owner::App(package) => !os && package.replace('-', "_") == *group,
                    _ => os,
                }
        }
    }
}

#[test]
fn a_parsed_manifest_is_written_one_way() {
    for seed in 1..=SEEDS {
        let mut rng = Rng(seed);
        let text = manifest_text(&mut rng);
        let manifest = Manifest::parse(&text)
            .unwrap_or_else(|e| panic!("seed {seed}: {text:?} refused: {e:?}"));
        assert_eq!(manifest.format(), text, "seed {seed}");
        assert_eq!(
            Manifest::parse(&manifest.format()),
            Ok(manifest),
            "seed {seed}"
        );
    }
}

#[test]
fn the_ceiling_holds_only_what_it_names_and_only_for_its_owner() {
    let (mut held, mut refused) = (0, 0);
    for seed in 1..=SEEDS {
        let mut rng = Rng(seed);
        let manifest = Manifest::parse(&manifest_text(&mut rng)).unwrap();
        for _ in 0..CALLS {
            let (row, owner) = call(&mut rng);
            let holds = manifest.holds(&row, &owner);
            let model = manifest
                .actions
                .iter()
                .any(|p| model_holds(p, &row, &owner));
            assert_eq!(
                holds, model,
                "seed {seed}: {row} of {owner:?} under {manifest:?}"
            );
            if holds {
                held += 1;
                assert!(
                    manifest.allows(&row),
                    "seed {seed}: {row} held, not allowed"
                );
            } else {
                refused += 1;
            }
            if !manifest.allows(&row) {
                assert!(!holds, "seed {seed}: {row} held, named by no entry");
            }
            // A package's group never holds an OS row, nor an OS group a package's.
            for pattern in &manifest.actions {
                if let Pattern::Group(group) = pattern {
                    let os = agentabi::is_reserved(group.split('_').next().unwrap());
                    let app = matches!(owner, Owner::App(_));
                    if pattern.holds(&row, &owner) {
                        assert_eq!(os, !app, "seed {seed}: {group}_* holds {row} of {owner:?}");
                    }
                }
            }
        }
    }
    assert!(held > 0 && refused > 0, "{held} held, {refused} refused");
}

/// A text one byte off a written manifest is refused, or reads as a manifest
/// that is written as that text again.
#[test]
fn a_manifest_one_byte_off_is_refused_or_written_one_way() {
    let bytes = b"abcz019_ *-=.\n ";
    for seed in 1..=SEEDS {
        let mut rng = Rng(seed);
        let mut text = manifest_text(&mut rng).into_bytes();
        let at = rng.below(text.len());
        match rng.below(3) {
            0 => text[at] = *rng.pick(bytes),
            1 => drop(text.remove(at)),
            _ => text.insert(at, *rng.pick(bytes)),
        }
        let Ok(text) = String::from_utf8(text) else {
            continue;
        };
        if let Ok(manifest) = Manifest::parse(&text) {
            assert_eq!(manifest.format(), text, "seed {seed}");
        }
    }
}
