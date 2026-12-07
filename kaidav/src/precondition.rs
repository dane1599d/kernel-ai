//! The `DAV:error` body of a refusal (RFC 4918 16): which precondition or
//! postcondition failed, named by its element. For sync it is how a server
//! says the token is no good (RFC 6578 3.2, `DAV:valid-sync-token`).

use crate::{Error, Limits};
use alloc::string::String;
use kaidoc::xml::{Event, Ns, Reader};

/// The condition a `DAV:error` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failed {
    /// `DAV:valid-sync-token`: start over with no token.
    ValidSyncToken,
    /// `DAV:number-of-matches-within-limits`: the REPORT matched too many.
    NumberOfMatchesWithinLimits,
    /// `DAV:no-conflicting-lock`, `DAV:lock-token-submitted`,
    /// `DAV:propfind-finite-depth` and the others: the element's local name.
    Other(String),
}

/// The first condition in `body`, `None` for a `DAV:error` that names none.
/// The body is read under the same limits as a multistatus.
pub fn precondition(body: &[u8], limits: &Limits) -> Result<Option<Failed>, Error> {
    if body.len() > limits.max_body {
        return Err(Error::TooLong {
            what: "body",
            max: limits.max_body,
        });
    }
    let xml = kaidoc::Limits {
        max_part: limits.max_body,
        max_depth: limits.max_depth,
        max_attrs: 16,
        max_value: 1024,
        ..kaidoc::Limits::default()
    };
    let mut reader = Reader::new(body, xml)?;
    let (mut depth, mut found, mut elements) = (0usize, None, 0usize);
    while let Some(event) = reader.event()? {
        match event {
            Event::Start(tag) => {
                elements += 1;
                if elements > limits.max_elements {
                    return Err(Error::TooMany {
                        what: "elements",
                        max: limits.max_elements,
                    });
                }
                depth += 1;
                match (depth, tag.ns, tag.local) {
                    (1, Ns::Dav, "error") => {}
                    (1, ..) => return Err(Error::Malformed("not a DAV:error")),
                    (2, ns, name) if found.is_none() => {
                        found = Some(match (ns, name) {
                            (Ns::Dav, "valid-sync-token") => Failed::ValidSyncToken,
                            (Ns::Dav, "number-of-matches-within-limits") => {
                                Failed::NumberOfMatchesWithinLimits
                            }
                            _ if name.len() <= limits.max_text => Failed::Other(String::from(name)),
                            _ => {
                                return Err(Error::TooLong {
                                    what: "name",
                                    max: limits.max_text,
                                });
                            }
                        });
                    }
                    _ => {}
                }
            }
            Event::End(..) => depth = depth.saturating_sub(1),
            Event::Text(_) => {}
        }
    }
    Ok(found)
}
