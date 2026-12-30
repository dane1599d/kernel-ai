//! The SBOM's non-crate parts (P8 row 5, ADR 0009 D6): the parts of
//! `xtask/notices.json` that no Cargo.lock entry covers (Limine, `core` and
//! `alloc`, the fonts, ...) are components of their own in the release's SBOM
//! (`.github/release/sbom.sh` writes them with a `pkg:generic/` purl), and
//! `cargo xtask notices --check-sbom` checks that they are all there.
//!
//! - **Which parts.** Every part of the hand list but those in
//!   [`WITHIN_A_CRATE`]: Noto Sans Mono is the glyph data of
//!   `noto-sans-mono-bitmap`, and the Tock file is source inside our own
//!   `netdest`, so the component of the crate that holds each of them already
//!   stands for them. The other parts name a crate only as the one whose
//!   approved licence exception covers them (Inter and JetBrains Mono are
//!   `gfx2d`'s assets, xcc is `ccserve`'s compiler): they are not that crate's.
//! - **Their licence** is the hand list's, judged as `licences check` and the
//!   notices judge it: `deny.toml`'s free class, or an exception for the crate
//!   the part names. So a font under OFL-1.1 passes through `gfx2d`'s exception,
//!   and a part under GPL, LGPL, MPL or no licence at all fails, as it would for
//!   a crate, unless `deny.toml` approves that exact part's crate for it.
//!   Nothing here widens what `deny.toml` allows.
//! - **A generic component the hand list does not name** is a problem too: a
//!   crate could otherwise slip past `deny.toml`'s check by a `pkg:generic/` purl.

use serde_json::Value;

/// The `pkg:generic/` purl prefix of a component that is not a crate.
pub const GENERIC: &str = "pkg:generic/";

/// Parts with no component of their own: they ride inside a crate the SBOM lists.
pub const WITHIN_A_CRATE: [&str; 2] = ["Noto Sans Mono", "Tock network capabilities"];

/// A part that has a component: its name, the version `sbom.sh` gives it (`None`
/// when the hand list's version is a prose line about the pinned toolchain, and
/// the component carries the toolchain's channel), its licence and the crate
/// that approves it.
#[derive(Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub version: Option<String>,
    pub licence: String,
    pub krate: Option<String>,
}

/// The hand list's text: the parts that have a component.
pub fn expected(notices_json: &str) -> Result<Vec<Part>, String> {
    let json: Value =
        serde_json::from_str(notices_json).map_err(|e| format!("notices.json: {e}"))?;
    let mut parts = Vec::new();
    for part in json["parts"].as_array().ok_or("notices.json: no parts")? {
        let field = |k: &str| part[k].as_str().map(str::to_owned);
        let (Some(name), Some(version)) = (field("name"), field("version")) else {
            return Err("notices.json: a part without a name or a version".into());
        };
        if WITHIN_A_CRATE.contains(&name.as_str()) {
            continue;
        }
        // "12.9.3", "4.1 (InterVariable.ttf)": the first word, if a version.
        let word = version.split(' ').next().unwrap_or_default();
        parts.push(Part {
            version: word
                .starts_with(|c: char| c.is_ascii_digit())
                .then(|| word.to_owned()),
            licence: field("licence").unwrap_or_default(),
            krate: field("crate"),
            name,
        });
    }
    Ok(parts)
}

/// Whether `component` is one of these (not a crate).
pub fn is_generic(component: &Value) -> bool {
    component["purl"]
        .as_str()
        .is_some_and(|purl| purl.starts_with(GENERIC))
}

/// What is wrong between the hand list `notices_json` and the CycloneDX
/// `sbom`: a part with no component (named, with its version), one whose
/// version or licence is not the hand list's, a generic component the hand
/// list does not name, and a part whose licence `rules` do not allow, whether
/// or not the SBOM lists it.
pub fn problems(
    notices_json: &str,
    sbom: &str,
    rules: &crate::licences::Rules,
) -> Result<Vec<String>, String> {
    let sbom: Value =
        serde_json::from_str(sbom).map_err(|e| format!("the SBOM is not JSON: {e}"))?;
    let components = sbom["components"]
        .as_array()
        .ok_or("the SBOM has no components")?;
    let generic: Vec<&Value> = components.iter().filter(|c| is_generic(c)).collect();
    let text = |c: &Value, k: &str| c[k].as_str().unwrap_or_default().to_owned();
    let expression = |c: &Value| {
        c["licenses"][0]["expression"]
            .as_str()
            .or_else(|| c["licenses"][0]["license"]["id"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let parts = expected(notices_json)?;
    let mut problems = Vec::new();
    for part in &parts {
        let shown = match &part.version {
            Some(version) => format!("{} {version}", part.name),
            None => part.name.clone(),
        };
        if let Err(why) = crate::licences::choose(&part.licence, rules, part.krate.as_deref()) {
            problems.push(format!(
                "xtask/notices.json: {shown}: `{}` is not allowed by deny.toml: {why}",
                part.licence
            ));
        }
        let Some(found) = generic.iter().find(|c| text(c, "name") == part.name) else {
            problems.push(format!(
                "xtask/notices.json lists {shown}; the SBOM does not"
            ));
            continue;
        };
        let version = text(found, "version");
        if version.is_empty() || part.version.as_ref().is_some_and(|v| *v != version) {
            problems.push(format!(
                "xtask/notices.json lists {shown}; the SBOM has {} {version}",
                part.name
            ));
        }
        if expression(found) != part.licence {
            problems.push(format!(
                "{shown}: the SBOM says `{}`, xtask/notices.json says `{}`",
                expression(found),
                part.licence
            ));
        }
    }
    for component in generic {
        let name = text(component, "name");
        if !parts.iter().any(|p| p.name == name) {
            problems.push(format!(
                "the SBOM has {name}, a non-crate part xtask/notices.json does not list"
            ));
        }
    }
    Ok(problems)
}

#[cfg(test)]
pub fn sample_components(notices_json: &str) -> Vec<Value> {
    let parts = expected(notices_json).unwrap();
    parts
        .into_iter()
        .map(|p| {
            let version = p.version.unwrap_or_else(|| "nightly-2026-10-14".into());
            serde_json::json!({
                "type": "library", "name": p.name, "version": version,
                "purl": format!("{GENERIC}{}@{version}", p.name.to_lowercase().replace(' ', "-")),
                "licenses": [{ "expression": p.licence }],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HAND: &str = r#"{"parts": [
        {"name": "core and alloc", "version": "rust-src of the pinned toolchain",
         "licence": "MIT OR Apache-2.0", "in": "x"},
        {"name": "Limine", "version": "12.9.3", "licence": "BSD-2-Clause", "in": "x"},
        {"name": "Noto Sans Mono", "version": "as rasterised by noto-sans-mono-bitmap 0.3.2",
         "licence": "OFL-1.1", "crate": "noto-sans-mono-bitmap", "in": "x"},
        {"name": "Inter", "version": "4.1 (InterVariable.ttf)", "licence": "OFL-1.1",
         "crate": "gfx2d", "in": "x"}
    ]}"#;

    fn deny() -> crate::licences::Rules {
        crate::licences::rules(&crate::workspace_root()).unwrap()
    }

    fn sbom(components: Vec<Value>) -> String {
        let mut all = vec![serde_json::json!({
            "name": "smoltcp", "version": "0.14.0", "purl": "pkg:cargo/smoltcp@0.14.0",
            "licenses": [{ "expression": "0BSD" }],
        })];
        all.extend(components);
        serde_json::json!({ "components": all }).to_string()
    }

    fn full() -> Vec<Value> {
        sample_components(HAND)
    }

    #[test]
    fn the_parts_with_a_component_leave_out_those_inside_a_crate() {
        let names: Vec<_> = expected(HAND)
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["core and alloc", "Limine", "Inter"]);
        let versions: Vec<_> = expected(HAND)
            .unwrap()
            .into_iter()
            .map(|p| p.version)
            .collect();
        assert_eq!(versions, [None, Some("12.9.3".into()), Some("4.1".into())]);
    }

    #[test]
    fn a_full_sbom_has_no_problem() {
        assert_eq!(
            problems(HAND, &sbom(full()), &deny()).unwrap(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_missing_limine_is_named() {
        let rest = full()
            .into_iter()
            .filter(|c| c["name"] != "Limine")
            .collect();
        assert_eq!(
            problems(HAND, &sbom(rest), &deny()).unwrap(),
            ["xtask/notices.json lists Limine 12.9.3; the SBOM does not"]
        );
    }

    #[test]
    fn a_part_at_another_version_or_under_another_licence_is_named() {
        let mut parts = full();
        parts[1]["version"] = "12.8.0".into();
        parts[1]["purl"] = "pkg:generic/limine@12.8.0".into();
        parts[2]["licenses"] = serde_json::json!([{ "expression": "MIT" }]);
        let found = problems(HAND, &sbom(parts), &deny()).unwrap();
        assert_eq!(
            found,
            [
                "xtask/notices.json lists Limine 12.9.3; the SBOM has Limine 12.8.0",
                "Inter 4.1: the SBOM says `MIT`, xtask/notices.json says `OFL-1.1`",
            ]
        );
    }

    /// The font's licence is the hand list's, and the exception for its crate
    /// (`gfx2d`) lets OFL-1.1 pass; a component named "Inter" has no
    /// exception of its own, which is what failed the release's check.
    #[test]
    fn an_ofl_font_is_judged_by_the_hand_list_and_its_crates_exception() {
        assert!(deny().clarified("Inter").is_none());
        assert!(crate::licences::choose("OFL-1.1", &deny(), Some("gfx2d")).is_ok());
        assert!(crate::licences::choose("OFL-1.1", &deny(), Some("Inter")).is_err());
        assert!(problems(HAND, &sbom(full()), &deny()).unwrap().is_empty());
    }

    /// A part under a licence `deny.toml` does not allow fails, listed in the
    /// SBOM or not, and a crate named for it does not help unless `deny.toml`
    /// approves that crate for that very licence.
    #[test]
    fn a_part_under_gpl_lgpl_mpl_or_no_licence_is_refused() {
        for licence in [
            "GPL-3.0-only",
            "LGPL-2.1-or-later",
            "MPL-2.0",
            "",
            "Proprietary",
        ] {
            for krate in [None, Some("gfx2d"), Some("noto-sans-mono-bitmap")] {
                let hand = serde_json::json!({ "parts": [{
                    "name": "Tool", "version": "1.0", "licence": licence, "in": "x",
                    "crate": krate,
                }] })
                .to_string();
                let listed = vec![serde_json::json!({
                    "name": "Tool", "version": "1.0", "purl": "pkg:generic/tool@1.0",
                    "licenses": [{ "expression": licence }],
                })];
                for sbom in [sbom(listed), sbom(vec![])] {
                    let found = problems(&hand, &sbom, &deny()).unwrap();
                    assert!(
                        found
                            .iter()
                            .any(|p| p.contains("is not allowed by deny.toml")),
                        "{licence:?} under {krate:?}: {found:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_generic_component_the_hand_list_does_not_name_is_refused() {
        let mut parts = full();
        parts.push(serde_json::json!({
            "name": "serde", "version": "1.0.0", "purl": "pkg:generic/serde@1.0.0",
            "licenses": [{ "expression": "MIT" }],
        }));
        assert_eq!(
            problems(HAND, &sbom(parts), &deny()).unwrap(),
            ["the SBOM has serde, a non-crate part xtask/notices.json does not list"]
        );
    }

    #[test]
    fn the_committed_hand_list_has_a_component_for_each_part_but_two() {
        let text =
            std::fs::read_to_string(crate::workspace_root().join("xtask/notices.json")).unwrap();
        let parts = expected(&text).unwrap();
        let names: Vec<_> = parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "core and alloc",
                "compiler_builtins",
                "Limine",
                "Inter",
                "JetBrains Mono",
                "xcc",
                "Unicode Character Database"
            ]
        );
        let sbom = sbom(sample_components(&text));
        assert_eq!(
            problems(&text, &sbom, &deny()).unwrap(),
            Vec::<String>::new()
        );
    }
}
