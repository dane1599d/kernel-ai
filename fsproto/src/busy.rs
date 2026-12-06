//! What a client does when `fs` answers [`Error::Busy`]: another caller's
//! action is open, and `fs` keeps one at a time. `fs` refuses such a request
//! before changing anything, so asking it again is always safe.
//!
//! An action is held for milliseconds: `index` embeds and chunks first and
//! holds one only to write and commit ready bytes, and a person's save is the
//! same. So a client asks again [`WAIT_MS`] apart, at most [`TRIES`] more
//! times: a backstop of 2 s for a holder that is slow (a TCG boot), never the
//! usual wait. Past it the answer is still Busy, which the caller shows.

use crate::{Error, Reply};

/// Most tries after the first.
pub const TRIES: u32 = 100;
/// Between two tries.
pub const WAIT_MS: u64 = 20;

/// Whether `reply` says another caller's action is open.
pub fn is_busy(reply: &Reply) -> bool {
    matches!(reply, Reply::Failed(Error::Busy))
}

/// `once`'s answer once it is not Busy (`busy` says which are), asked again
/// [`WAIT_MS`] apart through `sleep` at most [`TRIES`] more times; and how
/// many milliseconds it waited. An error from `once` is not retried: the
/// request never reached `fs`, or its answer did not come back.
pub fn retried<T, E>(
    mut once: impl FnMut() -> Result<T, E>,
    busy: impl Fn(&T) -> bool,
    mut sleep: impl FnMut(u64),
) -> (Result<T, E>, u64) {
    let mut waited = 0;
    for _ in 0..TRIES {
        match once() {
            Ok(answer) if busy(&answer) => {
                sleep(WAIT_MS);
                waited += WAIT_MS;
            }
            answer => return (answer, waited),
        }
    }
    (once(), waited)
}
