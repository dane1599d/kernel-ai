//! An inverse as one word, for the log and the `scriptrun` wire, and read
//! back: moved out of `undo.rs` whole (P4c-3).

use super::{Inverse, MemoryUndo, Name};
use alloc::format;
use alloc::string::String;

/// An inverse as one word, for the log and the `scriptrun` wire: `spec:1:2:3:2`,
/// `fs:12`, `none`. A held send's cancel is `none`: it lives in the shell's
/// memory only, so no log read back can cancel, or send, anything.
pub fn inverse_word(inverse: Option<Inverse>) -> String {
    match inverse {
        None | Some(Inverse::Unsend { .. }) => String::from("none"),
        Some(Inverse::Unread(raw)) => String::from(raw.as_str()),
        Some(Inverse::Spec {
            policy,
            preset,
            after,
        }) => format!("spec:{policy}:{preset}:{}:{}", after.0, after.1),
        Some(Inverse::Started(name)) => format!("started:{}", name.escaped()),
        Some(Inverse::Stopped(name)) => format!("stopped:{}", name.escaped()),
        Some(Inverse::Generation { from, to }) => format!("generation:{from}:{to}"),
        Some(Inverse::Local { from, to }) => format!("local:{from}:{to}"),
        Some(Inverse::Fs { txn }) => format!("fs:{txn}"),
        Some(Inverse::Refused { n }) => format!("refused:{n}"),
        Some(Inverse::Fired {
            rule,
            action,
            app,
            undo,
        }) => format!(
            "fired:{rule}:{}:{}:{}",
            action.escaped(),
            app.escaped(),
            u8::from(undo)
        ),
        Some(Inverse::Instruction { id, made }) => format!("instruction:{id}:{}", u8::from(made)),
        Some(Inverse::Profile { key }) => format!("profile:{key}"),
        Some(Inverse::Keep { app, on }) => format!("keep:{}:{}", app.escaped(), u8::from(on)),
        Some(Inverse::MemoryProposals { on }) => format!("proposals:{}", u8::from(on)),
        Some(Inverse::Goal { id, paused }) => format!("goal:{id}:{}", u8::from(paused)),
        Some(Inverse::Memory { id, how }) => match how {
            MemoryUndo::Forget => format!("memory:{id}:forget"),
            MemoryUndo::Restore(trash) => format!("memory:{id}:restore{trash}"),
            MemoryUndo::Edit(trash) => format!("memory:{id}:edit{trash}"),
        },
        Some(Inverse::Quota { agent, tokens }) => match tokens {
            Some(tokens) => format!("quota:{}:{tokens}", agent.escaped()),
            None => format!("quota:{}:none", agent.escaped()),
        },
        Some(Inverse::App { app, id }) => format!("app:{}:{id}", app.escaped()),
        Some(Inverse::Agent {
            name,
            badge,
            sha,
            from,
            to,
            removed,
        }) => format!(
            "agent:{}:{badge}:{}:{from}:{to}:{}",
            name.escaped(),
            comp_models::hex(&sha),
            u8::from(removed)
        ),
        Some(Inverse::Appearance {
            setting,
            before,
            after,
        }) => format!(
            "appearance:{}:{}:{}",
            setting.escaped(),
            before.escaped(),
            after.escaped()
        ),
        Some(Inverse::Refocus { to, from }) => {
            format!("refocus:{}:{}", to.escaped(), from.escaped())
        }
        Some(Inverse::Reopen(app)) => format!("reopen:{}", app.escaped()),
        Some(Inverse::Reclose { window, app }) => {
            format!("reclose:{}:{}", window.escaped(), app.escaped())
        }
        Some(Inverse::Grant { app, row, withheld }) => format!(
            "grant:{}:{}:{}",
            app.escaped(),
            row.escaped(),
            u8::from(withheld)
        ),
        Some(Inverse::NetGrant { id, held }) => format!("netgrant:{id}:{}", u8::from(held)),
        Some(Inverse::Model { back, from }) => format!(
            "model:{}:{}",
            back.map_or_else(|| String::from("none"), |b| comp_models::hex(&b)),
            comp_models::hex(&from)
        ),
        Some(Inverse::Fetched { sha }) => format!("fetched:{}", comp_models::hex(&sha)),
    }
}

/// [`inverse_word`] read back; `None` for a word it could not have written.
pub fn parse_inverse(text: &str) -> Option<Option<Inverse>> {
    let mut parts = text.split(':');
    let number = |part: Option<&str>| part?.parse::<u64>().ok();
    let inverse = match parts.next()? {
        "none" => return Some(None),
        "spec" => Inverse::Spec {
            policy: number(parts.next())?,
            preset: number(parts.next())?,
            after: (number(parts.next())?, number(parts.next())?),
        },
        "started" => Inverse::Started(Name::from_word(parts.next()?)?),
        "stopped" => Inverse::Stopped(Name::from_word(parts.next()?)?),
        "generation" => Inverse::Generation {
            from: number(parts.next())?,
            to: number(parts.next())?,
        },
        "local" => Inverse::Local {
            from: number(parts.next())?,
            to: number(parts.next())?,
        },
        "fs" => Inverse::Fs {
            txn: number(parts.next())?,
        },
        "fired" => Inverse::Fired {
            rule: number(parts.next())?,
            action: Name::from_word(parts.next()?)?,
            app: Name::from_word(parts.next()?)?,
            undo: flag(parts.next())?,
        },
        "profile" => Inverse::Profile {
            key: number(parts.next())?,
        },
        "keep" => Inverse::Keep {
            app: Name::from_word(parts.next()?)?,
            on: flag(parts.next())?,
        },
        "proposals" => Inverse::MemoryProposals {
            on: flag(parts.next())?,
        },
        "quota" => Inverse::Quota {
            agent: Name::from_word(parts.next()?)?,
            tokens: match parts.next()? {
                "none" => None,
                n => Some(n.parse().ok()?),
            },
        },
        "goal" => Inverse::Goal {
            id: number(parts.next())?,
            paused: flag(parts.next())?,
        },
        "memory" => Inverse::Memory {
            id: number(parts.next())?,
            how: match parts.next()? {
                "forget" => MemoryUndo::Forget,
                word => match (word.strip_prefix("restore"), word.strip_prefix("edit")) {
                    (Some(trash), _) => MemoryUndo::Restore(trash.parse().ok()?),
                    (_, Some(trash)) => MemoryUndo::Edit(trash.parse().ok()?),
                    _ => return None,
                },
            },
        },
        "agent" => Inverse::Agent {
            name: Name::from_word(parts.next()?)?,
            badge: u32::try_from(number(parts.next())?).ok()?,
            sha: crate::agentrestore::unhex(parts.next()?)?,
            from: number(parts.next())?,
            to: number(parts.next())?,
            removed: flag(parts.next())?,
        },
        "app" => Inverse::App {
            app: Name::from_word(parts.next()?)?,
            id: number(parts.next())?,
        },
        "appearance" => Inverse::Appearance {
            setting: Name::from_word(parts.next()?)?,
            before: Name::from_word(parts.next()?)?,
            after: Name::from_word(parts.next()?)?,
        },
        "instruction" => Inverse::Instruction {
            id: number(parts.next())?,
            made: flag(parts.next())?,
        },
        "refocus" => Inverse::Refocus {
            to: Name::from_word(parts.next()?)?,
            from: Name::from_word(parts.next()?)?,
        },
        "reopen" => Inverse::Reopen(Name::from_word(parts.next()?)?),
        "reclose" => Inverse::Reclose {
            window: Name::from_word(parts.next()?)?,
            app: Name::from_word(parts.next()?)?,
        },
        "grant" => Inverse::Grant {
            app: Name::from_word(parts.next()?)?,
            row: Name::from_word(parts.next()?)?,
            withheld: flag(parts.next())?,
        },
        "netgrant" => Inverse::NetGrant {
            id: u32::try_from(number(parts.next())?).ok()?,
            held: flag(parts.next())?,
        },
        "model" => {
            let sha = |part: Option<&str>| modelchan::listing::sha256(part?).ok();
            let back = match parts.next()? {
                "none" => None,
                hex => Some(sha(Some(hex))?),
            };
            Inverse::Model {
                back,
                from: sha(parts.next())?,
            }
        }
        "refused" => Inverse::Refused {
            n: number(parts.next())?,
        },
        "fetched" => Inverse::Fetched {
            sha: modelchan::listing::sha256(parts.next()?).ok()?,
        },
        _ => return None,
    };
    // A word with parts left over was not written by `inverse_word`: a name
    // with a `:` from before names were escaped (bug-hunt-3 H3-24). It is not
    // read as other values.
    parts.next().is_none().then_some(Some(inverse))
}

/// `0` or `1`.
fn flag(part: Option<&str>) -> Option<bool> {
    match part? {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}
