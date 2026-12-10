//! Music's play queue.

use kaiplaylist::{MAX_HISTORY, MAX_TRACKS, Queue, QueueError, Repeat};

fn q(ids: &[u32]) -> Queue {
    let mut q = Queue::new();
    for &i in ids {
        q.add_to_end(i).unwrap();
    }
    q
}

fn ids(q: &Queue) -> Vec<u32> {
    q.ids().collect()
}

/// Everything that must hold of any queue.
fn check(q: &Queue) {
    assert!(q.len() <= MAX_TRACKS);
    assert!(q.history_len() <= MAX_HISTORY);
    // The tracks to come plus the current one and those before it are the
    // list: count them.
    let upcoming = q.upcoming().count();
    match q.current() {
        Some(_) => assert!(upcoming < q.len()),
        // Ended: what played is behind the end.
        None if q.ended() => assert!(upcoming < q.len()),
        None => assert_eq!(upcoming, q.len()),
    }
    if let Some(i) = q.current_index() {
        assert!(i < q.len());
        assert_eq!(q.get(i), q.current());
    }
}

#[test]
fn an_empty_queue_has_nothing() {
    let mut e = Queue::new();
    assert!(e.is_empty() && e.current().is_none());
    assert_eq!(e.next_track(), None);
    assert_eq!(e.track_ended(), None);
    assert_eq!(e.back(), None);
    assert_eq!(e.remove(0), Err(QueueError::NoSuchTrack));
    assert_eq!(e.move_track(0, 0), Err(QueueError::NoSuchTrack));
    assert_eq!(e.jump_to(0), Err(QueueError::NoSuchTrack));
    e.clear();
    for r in [Repeat::Off, Repeat::All, Repeat::One] {
        e.set_repeat(r);
        assert_eq!(e.next_track(), None);
        assert_eq!(e.track_ended(), None);
    }
    e.set_shuffle(true, 7);
    assert_eq!(e.next_track(), None);
    e.set_shuffle(false, 0);
    assert_eq!(e.upcoming().count(), 0);
    check(&e);
}

#[test]
fn next_walks_the_list_and_stops_at_the_end() {
    let mut p = q(&[10, 20, 30]);
    assert_eq!(p.current(), None);
    assert_eq!(p.next_track(), Some(10));
    assert_eq!(p.current_index(), Some(0));
    assert_eq!(p.next_track(), Some(20));
    assert_eq!(p.upcoming().collect::<Vec<_>>(), [30]);
    assert_eq!(p.next_track(), Some(30));
    assert_eq!(p.next_track(), None, "repeat off stops");
    assert_eq!(p.current(), Some(30), "and leaves the last one current");
    assert_eq!(p.track_ended(), None);
    // Back goes through what played.
    let b = p.back().unwrap();
    assert_eq!((b.id, b.restarted), (20, false));
    assert_eq!(p.back().map(|b| b.id), Some(10));
    let again = p.back().unwrap();
    assert_eq!(
        (again.id, again.restarted),
        (10, true),
        "no more history: play it again"
    );
    assert_eq!(p.next_track(), Some(20));
    check(&p);
}

#[test]
fn repeat_all_goes_round_and_repeat_one_holds_until_next() {
    let mut p = q(&[1, 2, 3]);
    p.set_repeat(Repeat::All);
    let seen: Vec<_> = (0..7).map(|_| p.track_ended().unwrap()).collect();
    assert_eq!(seen, [1, 2, 3, 1, 2, 3, 1]);
    // Repeat one: a track that ends plays again; Next still moves on.
    let mut o = q(&[1, 2, 3]);
    o.set_repeat(Repeat::One);
    assert_eq!(o.next_track(), Some(1));
    assert_eq!(o.track_ended(), Some(1));
    assert_eq!(o.track_ended(), Some(1));
    assert_eq!(o.next_track(), Some(2));
    assert_eq!(o.track_ended(), Some(2));
    assert_eq!(o.next_track(), Some(3));
    assert_eq!(o.track_ended(), Some(3), "a track that ends still repeats");
    assert_eq!(
        o.next_track(),
        Some(1),
        "Next at the end goes round, as with all"
    );
    assert_eq!(o.track_ended(), Some(1));
    // Repeat one of one track, then Next, with repeat all it plays again.
    let mut s = q(&[9]);
    s.set_repeat(Repeat::All);
    assert_eq!(s.next_track(), Some(9));
    assert_eq!(s.next_track(), Some(9));
    assert_eq!(s.track_ended(), Some(9));
    check(&s);
}

#[test]
fn play_next_goes_after_the_current_track() {
    let mut p = q(&[1, 2, 3]);
    assert_eq!(p.play_next(9), Ok(0), "nothing current: at the start");
    assert_eq!(ids(&p), [9, 1, 2, 3]);
    assert_eq!(p.next_track(), Some(9));
    assert_eq!(p.play_next(8), Ok(1));
    assert_eq!(p.play_next(7), Ok(2), "a second one goes after the first");
    assert_eq!(ids(&p), [9, 8, 7, 1, 2, 3]);
    assert_eq!(p.next_track(), Some(8));
    assert_eq!(p.next_track(), Some(7));
    assert_eq!(p.next_track(), Some(1));
    // Removing one that waits, and Back, leave the rest in order.
    let mut w = q(&[1, 2]);
    w.next_track();
    w.play_next(10).unwrap();
    w.play_next(11).unwrap();
    w.play_next(12).unwrap();
    assert_eq!(ids(&w), [1, 10, 11, 12, 2]);
    w.remove(2).unwrap();
    w.play_next(13).unwrap();
    assert_eq!(w.upcoming().collect::<Vec<_>>(), [10, 12, 13, 2]);
    assert_eq!(w.next_track(), Some(10));
    w.play_next(14).unwrap();
    assert_eq!(w.upcoming().collect::<Vec<_>>(), [12, 13, 14, 2]);
    // The same track twice is two places.
    assert_eq!(p.play_next(1), Ok(4));
    assert_eq!(p.next_track(), Some(1));
    assert_eq!(p.current_index(), Some(4));
    assert_eq!(p.next_track(), Some(2));
    check(&p);
}

#[test]
fn removing_tracks_including_the_current_one() {
    let mut p = q(&[1, 2, 3, 4]);
    p.next_track();
    p.next_track();
    assert_eq!(p.current(), Some(2));
    // Before the current one: it stays current.
    let r = p.remove(0).unwrap();
    assert_eq!((r.id, r.was_current, r.now), (1, false, Some(2)));
    assert_eq!(p.current_index(), Some(0));
    // After it: nothing changes.
    let r = p.remove(2).unwrap();
    assert_eq!((r.id, r.was_current, r.now), (4, false, Some(2)));
    // The current one: the one after it plays.
    let r = p.remove(0).unwrap();
    assert_eq!((r.id, r.was_current, r.now), (2, true, Some(3)));
    assert_eq!(p.current(), Some(3));
    // The current one and last: repeat off ends, repeat all starts again.
    let mut e = q(&[1, 2]);
    e.next_track();
    e.next_track();
    let r = e.remove(1).unwrap();
    assert_eq!((r.was_current, r.now), (true, None));
    assert_eq!(e.current(), None);
    assert!(e.ended());
    assert_eq!(e.next_track(), None, "Next stays at the end");
    let mut a = q(&[1, 2]);
    a.set_repeat(Repeat::All);
    a.next_track();
    a.next_track();
    let r = a.remove(1).unwrap();
    assert_eq!((r.was_current, r.now), (true, Some(1)));
    // The only track.
    let mut one = q(&[5]);
    one.next_track();
    let r = one.remove(0).unwrap();
    assert_eq!((r.was_current, r.now), (true, None));
    assert!(one.is_empty());
    assert_eq!(one.back(), None);
    assert_eq!(one.remove(0), Err(QueueError::NoSuchTrack));
    // A removed track is gone from the history.
    let mut h = q(&[1, 2, 3]);
    h.next_track();
    h.next_track();
    h.next_track();
    h.remove(1).unwrap();
    assert_eq!(h.back().map(|b| b.id), Some(1));
    // Repeat one and the current track removed: the next one plays.
    let mut r1 = q(&[1, 2]);
    r1.set_repeat(Repeat::One);
    r1.next_track();
    assert_eq!(r1.remove(0).unwrap().now, Some(2));
    check(&p);
    check(&h);
}

#[test]
fn moving_tracks() {
    let mut p = q(&[1, 2, 3, 4, 5]);
    p.next_track();
    p.next_track();
    assert_eq!(p.current(), Some(2));
    assert_eq!(p.move_track(0, 3), Ok(3));
    assert_eq!(ids(&p), [2, 3, 4, 1, 5]);
    assert_eq!(p.current(), Some(2), "the current track is still it");
    assert_eq!(p.current_index(), Some(0));
    assert_eq!(
        p.upcoming().collect::<Vec<_>>(),
        [3, 4, 1, 5],
        "and the order follows the list"
    );
    assert_eq!(p.move_track(2, 2), Ok(2), "the same place");
    assert_eq!(ids(&p), [2, 3, 4, 1, 5]);
    assert_eq!(p.move_track(1, 99), Ok(4), "past the end is the end");
    assert_eq!(ids(&p), [2, 4, 1, 5, 3]);
    assert_eq!(p.move_track(1, usize::MAX), Ok(4));
    assert_eq!(p.move_track(5, 0), Err(QueueError::NoSuchTrack));
    assert_eq!(p.move_track(usize::MAX, 0), Err(QueueError::NoSuchTrack));
    assert_eq!(p.move_track(4, 0), Ok(0));
    assert_eq!(p.current_index(), Some(1));
    // Moving the one track.
    let mut one = q(&[1]);
    assert_eq!(one.move_track(0, 5), Ok(0));
    check(&p);
}

#[test]
fn clear_keeps_the_settings_and_drops_everything_else() {
    let mut p = q(&[1, 2, 3]);
    p.set_repeat(Repeat::All);
    p.set_shuffle(true, 3);
    p.next_track();
    p.next_track();
    p.clear();
    assert!(p.is_empty() && p.current().is_none());
    assert_eq!(p.history_len(), 0);
    assert_eq!((p.repeat(), p.shuffled()), (Repeat::All, true));
    assert_eq!(p.back(), None);
    assert_eq!(p.add_to_end(4), Ok(0));
    assert_eq!(p.next_track(), Some(4));
}

#[test]
fn shuffle_plays_every_track_once_a_round_with_the_current_first() {
    let ids100: Vec<u32> = (0..100).collect();
    let mut p = q(&ids100);
    p.next_track();
    p.next_track();
    p.next_track();
    assert_eq!(p.current(), Some(2));
    p.set_shuffle(true, 42);
    assert_eq!(p.current(), Some(2), "the current track is kept");
    assert_eq!(p.current_index(), Some(2));
    let mut seen = vec![p.current().unwrap()];
    while let Some(t) = p.next_track() {
        seen.push(t);
    }
    assert_eq!(seen.len(), 100);
    let mut sorted = seen.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, ids100, "every track once");
    assert_ne!(
        seen,
        {
            let mut s = seen.clone();
            s.sort_unstable();
            s
        },
        "and not in order"
    );
    // The same seed is the same order; another seed another.
    let order = |seed| {
        let mut p = q(&ids100);
        p.set_shuffle(true, seed);
        p.upcoming().collect::<Vec<_>>()
    };
    assert_eq!(order(5), order(5));
    assert_ne!(order(5), order(6));
    assert_ne!(order(0), order(u64::MAX));
    // Turned off, the list's order is back, the current track where it is.
    p.set_shuffle(false, 0);
    assert_eq!(p.current_index(), Some(p.current().unwrap() as usize));
    check(&p);
}

#[test]
fn a_round_of_repeat_all_shuffle_never_starts_on_the_track_that_just_played() {
    for seed in 0..200u64 {
        for n in [2u32, 3, 5] {
            let mut p = q(&(0..n).collect::<Vec<_>>());
            p.set_repeat(Repeat::All);
            p.set_shuffle(true, seed);
            p.next_track();
            let mut last = p.current().unwrap();
            let mut round = vec![last];
            for _ in 0..(n * 6) {
                let t = p.track_ended().unwrap();
                assert_ne!(t, last, "seed {seed} n {n}");
                round.push(t);
                last = t;
            }
            // Every window of one round holds each track once.
            for w in round.chunks_exact(n as usize) {
                let mut s = w.to_vec();
                s.sort_unstable();
                s.dedup();
                assert_eq!(s.len(), n as usize, "seed {seed} n {n}: {round:?}");
            }
        }
    }
}

#[test]
fn shuffle_is_not_biased_toward_any_place() {
    // Where track 0 lands among 8, over many seeds: each place near 1/8.
    let mut count = [0u32; 8];
    for seed in 0..8000u64 {
        let mut p = q(&[0, 1, 2, 3, 4, 5, 6, 7]);
        p.set_shuffle(true, seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        // No current track: the whole order is shuffled.
        let at = p.upcoming().position(|t| t == 0).unwrap();
        count[at] += 1;
    }
    for (i, c) in count.iter().enumerate() {
        assert!((800..1200).contains(c), "place {i}: {c}");
    }
}

#[test]
fn a_one_track_shuffle() {
    let mut p = q(&[7]);
    p.set_shuffle(true, 1);
    assert_eq!(p.next_track(), Some(7));
    assert_eq!(p.next_track(), None);
    p.set_repeat(Repeat::All);
    assert_eq!(p.next_track(), Some(7));
    assert_eq!(p.track_ended(), Some(7));
    p.set_shuffle(true, 2);
    assert_eq!(p.current(), Some(7));
    let mut two = q(&[1, 2]);
    two.set_shuffle(true, 9);
    two.set_repeat(Repeat::All);
    let first = two.next_track().unwrap();
    let second = two.next_track().unwrap();
    assert_ne!(second, first);
    assert_eq!(
        two.next_track().unwrap(),
        first,
        "a new round does not start on the track that just played"
    );
}

#[test]
fn tracks_added_in_shuffle_play_this_round_and_play_next_is_next() {
    let mut p = q(&[1, 2, 3, 4]);
    p.set_shuffle(true, 11);
    p.next_track();
    let cur = p.current().unwrap();
    p.add_to_end(99).unwrap();
    assert!(p.upcoming().any(|t| t == 99), "it plays this round");
    assert_eq!(ids(&p).last(), Some(&99), "the list shows it at the end");
    p.play_next(77).unwrap();
    assert_eq!(p.next_track(), Some(77));
    let mut rest: Vec<u32> = p.upcoming().collect();
    rest.sort_unstable();
    let mut want: Vec<u32> = (1..=4).filter(|&i| i != cur).chain([99]).collect();
    want.sort_unstable();
    // Everything not yet played this round is still to come, once.
    assert_eq!(rest, want);
    check(&p);
}

#[test]
fn jumping_to_a_track() {
    let mut p = q(&[1, 2, 3, 4]);
    assert_eq!(p.jump_to(2), Ok(3));
    assert_eq!(p.current_index(), Some(2));
    assert_eq!(p.next_track(), Some(4));
    assert_eq!(p.jump_to(0), Ok(1));
    assert_eq!(p.jump_to(0), Ok(1), "to the one playing: no history added");
    let before = p.history_len();
    assert_eq!(p.jump_to(0), Ok(1));
    assert_eq!(p.history_len(), before);
    assert_eq!(p.jump_to(4), Err(QueueError::NoSuchTrack));
    assert_eq!(p.back().map(|b| b.id), Some(4));
    // In shuffle it starts a round with that track first.
    p.set_shuffle(true, 3);
    assert_eq!(p.jump_to(3), Ok(4));
    assert_eq!(p.current(), Some(4));
    assert_eq!(p.upcoming().count(), 3);
    check(&p);
}

#[test]
fn the_history_is_capped_and_drops_the_oldest() {
    let n = MAX_HISTORY as u32 + 50;
    let mut p = q(&(0..n + 1).collect::<Vec<_>>());
    for _ in 0..=n {
        p.next_track();
    }
    assert_eq!(p.current(), Some(n));
    assert_eq!(p.history_len(), MAX_HISTORY);
    let mut backs = 0;
    let mut last = n;
    while let Some(b) = p.back() {
        if b.restarted {
            break;
        }
        assert_eq!(b.id, last - 1);
        last = b.id;
        backs += 1;
    }
    assert_eq!(backs, MAX_HISTORY);
    assert_eq!(last, n - MAX_HISTORY as u32);
}

#[test]
fn a_hundred_thousand_tracks_and_not_one_more() {
    let mut p = Queue::new();
    for i in 0..MAX_TRACKS as u32 {
        assert_eq!(p.add_to_end(i), Ok(i as usize));
    }
    assert_eq!(p.add_to_end(0), Err(QueueError::Full));
    assert_eq!(p.play_next(0), Err(QueueError::Full));
    assert_eq!(p.len(), MAX_TRACKS);
    p.set_shuffle(true, 99);
    let mut seen = vec![false; MAX_TRACKS];
    p.set_repeat(Repeat::Off);
    let mut n = 0;
    while let Some(t) = p.next_track() {
        assert!(!seen[t as usize]);
        seen[t as usize] = true;
        n += 1;
    }
    assert_eq!(n, MAX_TRACKS);
    assert!(seen.iter().all(|&s| s));
    // A removal makes room.
    p.remove(0).unwrap();
    assert_eq!(p.add_to_end(1), Ok(MAX_TRACKS - 1));
    p.clear();
    assert_eq!(p.len(), 0);
}

#[test]
fn any_run_of_operations_keeps_the_queue_whole() {
    // A deterministic run of 30,000 random operations, checked as it goes.
    let mut s = 0x1234_5678_9abc_def0u64;
    let mut rnd = move |n: usize| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % n as u64) as usize
    };
    let mut p = Queue::new();
    for step in 0..30_000u32 {
        let len = p.len();
        match rnd(14) {
            0 | 1 => {
                let _ = p.add_to_end(step);
            }
            2 => {
                let _ = p.play_next(step);
            }
            3 => {
                let _ = p.remove(rnd(len + 2));
            }
            4 => {
                let _ = p.move_track(rnd(len + 2), rnd(len + 2));
            }
            5 | 6 => {
                p.next_track();
            }
            7 => {
                p.track_ended();
            }
            8 => {
                p.back();
            }
            9 => {
                let _ = p.jump_to(rnd(len + 2));
            }
            10 => p.set_shuffle(rnd(2) == 0, rnd(1000) as u64),
            11 => p.set_repeat([Repeat::Off, Repeat::All, Repeat::One][rnd(3)]),
            12 if rnd(40) == 0 => p.clear(),
            _ => {}
        }
        check(&p);
        // The order is a permutation of the list.
        let mut want = ids(&p);
        let mut have: Vec<u32> = {
            let mut up: Vec<u32> = p.upcoming().collect();
            up.extend(p.current());
            assert!(up.len() <= p.len());
            up
        };
        want.sort_unstable();
        have.sort_unstable();
        assert!(have.len() <= want.len());
        // Every track to come, and the current one, is in the list, each as often as it is there.
        let mut left = want.iter();
        assert!(
            have.iter().all(|h| left.any(|w| w == h)),
            "{have:?} not in {want:?}"
        );
        // With nothing played in this order, all of it is to come.
        if p.current().is_none() && !p.ended() {
            assert_eq!(have, want);
        }
        if p.len() > 300 {
            p.clear();
        }
    }
}
