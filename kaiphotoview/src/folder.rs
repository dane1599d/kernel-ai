//! Next and previous through a sorted list of files.

use core::cmp::Ordering;

/// Which way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Next,
    Previous,
}

/// Where `step` takes the viewer from `current`, in `list`, which is sorted
/// ascending by `cmp`; none for an empty list or when there is nowhere else
/// to go. `current` need not be in the list (the file was deleted or renamed
/// away): next is then the first entry after it in order and previous the
/// last one before it. With `wrap`, the end goes round to the other.
pub fn step<T>(
    list: &[T],
    current: &T,
    step: Step,
    wrap: bool,
    cmp: impl Fn(&T, &T) -> Ordering,
) -> Option<usize> {
    let n = list.len();
    if n == 0 {
        return None;
    }
    // The first entry not before `current`, and the first after it.
    let at = list.partition_point(|x| cmp(x, current) == Ordering::Less);
    let after = list.partition_point(|x| cmp(x, current) != Ordering::Greater);
    let found = if at < after { Some(at) } else { None };
    let to = match step {
        Step::Next if after < n => Some(after),
        Step::Next => wrap.then_some(0),
        Step::Previous if at > 0 => Some(at - 1),
        Step::Previous => wrap.then(|| n - 1),
    }?;
    // Going round to the file already shown is going nowhere.
    (found != Some(to)).then_some(to)
}

/// `current`'s place in `list` as (number from 1, of how many), none when it
/// is not there.
pub fn position<T>(
    list: &[T],
    current: &T,
    cmp: impl Fn(&T, &T) -> Ordering,
) -> Option<(usize, usize)> {
    let at = list.partition_point(|x| cmp(x, current) == Ordering::Less);
    (at < list.len() && cmp(&list[at], current) == Ordering::Equal).then_some((at + 1, list.len()))
}

/// File names in the order a person expects: letters without regard to case
/// (ASCII), runs of digits by their number (`img2` before `img10`), and a
/// tie broken by the bytes so the order is total.
pub fn cmp_names(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    loop {
        match (x.first(), y.first()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(&p), Some(&q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let (dx, rx) = digits(x);
                let (dy, ry) = digits(y);
                // Without leading zeros: a longer run is the bigger number.
                let (tx, ty) = (strip(dx), strip(dy));
                let order = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty));
                if order != Ordering::Equal {
                    return order;
                }
                (x, y) = (rx, ry);
            }
            (Some(&p), Some(&q)) => {
                let order = p.to_ascii_lowercase().cmp(&q.to_ascii_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                (x, y) = (&x[1..], &y[1..]);
            }
        }
    }
}

fn digits(s: &[u8]) -> (&[u8], &[u8]) {
    let n = s.iter().take_while(|c| c.is_ascii_digit()).count();
    s.split_at(n)
}

fn strip(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|&&c| c == b'0').count();
    &s[n..]
}
