//! What plays next: "play next" first in, first out across a move, an ended
//! queue, Back in shuffle after a new round or a jump, an add in shuffle and
//! repeat-one's Next on the last track.

use kaiplaylist::{Queue, Repeat};

fn q(ids: impl IntoIterator<Item = u32>) -> Queue {
    let mut q = Queue::new();
    for i in ids {
        q.add_to_end(i).unwrap();
    }
    q
}

fn ids(q: &Queue) -> Vec<u32> {
    q.ids().collect()
}

fn upcoming(q: &Queue) -> Vec<u32> {
    q.upcoming().collect()
}

/// Plays `ids` to the last and removes it while it plays.
fn ended(ids: impl IntoIterator<Item = u32>) -> Queue {
    let mut p = q(ids);
    while p.next_track().is_some() {}
    let last = p.current_index().unwrap();
    let r = p.remove(last).unwrap();
    assert_eq!((r.was_current, r.now), (true, None));
    p
}

// ---- play next across a move ----

#[test]
fn a_move_keeps_play_next_first_in_first_out() {
    // Two "play next", any move, and a third plays after both.
    let mut p = q(1..=5);
    p.next_track();
    p.play_next(100).unwrap();
    p.play_next(101).unwrap();
    assert_eq!(p.move_track(6, 1), Ok(1));
    assert_eq!(ids(&p), [1, 5, 100, 101, 2, 3, 4]);
    p.play_next(102).unwrap();
    assert_eq!(upcoming(&p), [5, 100, 101, 102, 2, 3, 4]);
    // A move after the waiting ones leaves them as they were.
    let mut p = q(1..=5);
    p.next_track();
    p.play_next(100).unwrap();
    p.play_next(101).unwrap();
    p.move_track(5, 3).unwrap();
    p.play_next(102).unwrap();
    assert_eq!(upcoming(&p), [100, 101, 102, 4, 2, 3, 5]);
    // One of them moved to the end still waits: the new one goes after it.
    let mut p = q(1..=3);
    p.next_track();
    p.play_next(100).unwrap();
    p.play_next(101).unwrap();
    p.move_track(1, 99).unwrap();
    p.play_next(102).unwrap();
    assert_eq!(upcoming(&p), [101, 2, 3, 100, 102]);
    // Swapped among themselves: the new one after both.
    let mut p = q(1..=3);
    p.next_track();
    p.play_next(100).unwrap();
    p.play_next(101).unwrap();
    p.move_track(2, 1).unwrap();
    p.play_next(102).unwrap();
    assert_eq!(upcoming(&p), [101, 100, 102, 2, 3]);
    // With nothing played yet, the same.
    let mut p = q(1..=3);
    p.play_next(100).unwrap();
    p.play_next(101).unwrap();
    p.move_track(4, 0).unwrap();
    p.play_next(102).unwrap();
    assert_eq!(upcoming(&p), [3, 100, 101, 102, 1, 2]);
    // The current track moved past them: they are behind it, and a new one
    // goes right after it.
    let mut p = q(1..=3);
    p.next_track();
    p.play_next(100).unwrap();
    p.move_track(0, 99).unwrap();
    assert_eq!(p.current(), Some(1));
    p.play_next(102).unwrap();
    assert_eq!(upcoming(&p), [102]);
}

#[test]
fn any_run_of_moves_keeps_play_next_first_in_first_out() {
    // Each "play next" plays after every earlier one still waiting, through
    // any run of adds, moves, removes and Nexts, shuffled or not.
    let mut s = 0x0123_4567_89ab_cdefu64;
    let mut rnd = move |n: usize| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % n as u64) as usize
    };
    for (shuffled, repeat) in [
        (false, Repeat::Off),
        (false, Repeat::All),
        (true, Repeat::Off),
        (true, Repeat::One),
    ] {
        let mut p = q(0..20);
        p.set_shuffle(shuffled, 5);
        p.set_repeat(repeat);
        let mut waiting: Vec<u32> = Vec::new();
        for step in 1000..11_000u32 {
            let len = p.len();
            match rnd(8) {
                0 => {
                    let _ = p.add_to_end(step);
                }
                1 | 2 => {
                    p.play_next(step).unwrap();
                    let up = upcoming(&p);
                    let at = up.iter().position(|&t| t == step).unwrap();
                    for w in &waiting {
                        assert!(up[..at].contains(w), "{shuffled} {step}: {w} {up:?}");
                    }
                    // It lands right after the last one still waiting, or
                    // first when none wait.
                    let last = waiting
                        .iter()
                        .filter_map(|w| up.iter().position(|t| t == w))
                        .max();
                    assert_eq!(at, last.map_or(0, |l| l + 1), "{shuffled} {step}: {up:?}");
                    waiting.push(step);
                }
                3 | 4 => {
                    let _ = p.move_track(rnd(len + 1), rnd(len + 1));
                }
                5 => {
                    let _ = p.remove(rnd(len + 1));
                }
                _ => {
                    p.next_track();
                }
            }
            // What has played, or gone behind the current track, waits no
            // more.
            let up = upcoming(&p);
            waiting.retain(|w| up.contains(w));
            if p.len() > 60 {
                p.clear();
                waiting.clear();
                for i in 0..20 {
                    p.add_to_end(i).unwrap();
                }
            }
        }
    }
}

#[test]
fn a_moved_ordinary_track_is_not_a_waiting_one() {
    // Tracks 1-5, 1 playing, 100 waiting; 5 moved in front of it and back
    // out again: it is an ordinary track, so 101 goes right after 100.
    let mut p = q(1..=5);
    p.next_track();
    p.play_next(100).unwrap();
    p.move_track(5, 1).unwrap();
    p.move_track(1, 5).unwrap();
    assert_eq!(p.next_track(), Some(100));
    p.play_next(101).unwrap();
    assert_eq!(upcoming(&p), [101, 2, 3, 4, 5]);
    // The same while 100 still waits: the new one is the second, not last.
    let mut p = q(1..=5);
    p.next_track();
    p.play_next(100).unwrap();
    p.move_track(5, 1).unwrap();
    p.move_track(1, 5).unwrap();
    p.play_next(101).unwrap();
    assert_eq!(upcoming(&p), [100, 101, 2, 3, 4, 5]);
}

#[test]
fn removing_a_play_next_does_not_leave_ordinary_tracks_waiting() {
    // Tracks 1-4, 1 playing, 100 and 101 waiting, 3 moved in between them
    // (an ordinary track, not waiting): removing 101 leaves 100 the only
    // one waiting, so 102 goes right after it, ahead of 2 and 3.
    let mut p = q(1..=4);
    p.next_track();
    p.play_next(100).unwrap();
    p.play_next(101).unwrap();
    p.move_track(3, 2).unwrap();
    assert_eq!(upcoming(&p), [100, 2, 101, 3, 4]);
    let at = p.ids().position(|i| i == 101).unwrap();
    p.remove(at).unwrap();
    p.play_next(102).unwrap();
    assert_eq!(upcoming(&p), [100, 102, 2, 3, 4]);
}

#[test]
fn back_and_a_jump_drop_the_play_next_place() {
    // Back with a "play next" waiting: the next one goes right after the
    // track Back went to, not after the old one.
    let mut p = q(1..=4);
    p.next_track();
    p.next_track();
    p.play_next(100).unwrap();
    assert_eq!(p.back().map(|b| b.id), Some(1));
    p.play_next(101).unwrap();
    assert_eq!(upcoming(&p), [101, 2, 100, 3, 4]);
    // A jump the same.
    let mut p = q(1..=4);
    p.next_track();
    p.play_next(100).unwrap();
    assert_eq!(p.jump_to(4), Ok(4));
    p.play_next(101).unwrap();
    assert_eq!(upcoming(&p), [101]);
}

#[test]
fn a_new_round_after_removing_the_last_track_does_not_start_on_the_one_before() {
    // Removing the playing last track with repeat on goes round, and the new
    // round does not start on the track just heard before it.
    for seed in 0..200u64 {
        let mut p = q(0..3);
        p.set_repeat(Repeat::One);
        p.set_shuffle(true, seed);
        let round: Vec<u32> = (0..3).map(|_| p.next_track().unwrap()).collect();
        let r = p.remove(round[2] as usize).unwrap();
        assert!(r.was_current, "seed {seed}");
        assert_ne!(r.now, Some(round[1]), "seed {seed}");
        assert_eq!(p.upcoming().count(), 1, "seed {seed}");
    }
}

#[test]
fn a_new_round_after_the_end_does_not_start_on_the_last_played() {
    // Ended, then repeat on: the new round does not start on the last track
    // that played before the end.
    for seed in 0..200u64 {
        let mut p = q(0..3);
        p.set_shuffle(true, seed);
        let round: Vec<u32> = (0..3).map(|_| p.next_track().unwrap()).collect();
        p.remove(round[2] as usize).unwrap();
        assert!(p.ended());
        p.set_repeat(Repeat::All);
        let first = p.next_track().unwrap();
        assert_ne!(first, round[1], "seed {seed}");
    }
}

#[test]
fn a_shuffle_toggle_drops_the_play_next_place() {
    let mut p = q(1..=4);
    p.next_track();
    p.play_next(100).unwrap();
    p.set_shuffle(true, 3);
    p.set_shuffle(false, 0);
    p.play_next(101).unwrap();
    assert_eq!(upcoming(&p), [101, 100, 2, 3, 4]);
}

// ---- an ended queue ----

#[test]
fn removing_the_last_track_while_it_plays_ends_the_queue() {
    let mut e = q([1, 2]);
    e.next_track();
    e.next_track();
    let r = e.remove(1).unwrap();
    assert_eq!((r.id, r.was_current, r.now), (2, true, None));
    assert!(e.ended());
    assert_eq!((e.current(), e.current_index()), (None, None));
    assert_eq!(e.upcoming().count(), 0);
    assert_eq!(e.next_track(), None, "Next stays at the end, as at the end");
    assert_eq!(e.track_ended(), None);
    assert_eq!(e.next_track(), None);
    assert!(e.ended());
    // A track added after the end is what Next plays.
    e.add_to_end(3).unwrap();
    assert_eq!(upcoming(&e), [3]);
    assert_eq!(e.next_track(), Some(3));
    assert!(!e.ended());
    assert_eq!(e.back().map(|b| b.id), Some(1));
    // Not ended: before anything plays, after a clear, the only track gone.
    assert!(!q([1]).ended());
    let mut c = ended([1, 2]);
    c.clear();
    assert!(!c.ended());
    assert!(!ended([1]).ended(), "empty, not ended");
}

#[test]
fn an_ended_queue_keeps_its_end_through_changes() {
    // Play next goes first after the end, a later one after it.
    let mut e = ended([1, 2, 3]);
    e.add_to_end(8).unwrap();
    assert_eq!(e.play_next(7), Ok(2));
    e.play_next(9).unwrap();
    assert_eq!(ids(&e), [1, 2, 7, 9, 8]);
    assert_eq!(upcoming(&e), [7, 9, 8]);
    // Removing a track before the end: still ended, the same to come.
    e.remove(0).unwrap();
    assert!(e.ended());
    assert_eq!(upcoming(&e), [7, 9, 8]);
    // A move: the end stays after the track it followed.
    e.move_track(3, 0).unwrap();
    assert_eq!(ids(&e), [8, 2, 7, 9]);
    assert_eq!(upcoming(&e), [7, 9]);
    e.play_next(10).unwrap();
    assert_eq!(upcoming(&e), [7, 9, 10]);
    assert_eq!(e.next_track(), Some(7));
    // Back plays the track before the end.
    let mut b = ended([1, 2, 3]);
    let back = b.back().unwrap();
    assert_eq!((back.id, back.restarted), (2, false));
    assert_eq!(b.next_track(), None, "2 is the last now");
    // Repeat turned on goes round again.
    let mut r = ended([1, 2, 3]);
    r.set_repeat(Repeat::All);
    assert_eq!(r.next_track(), Some(1));
    // Jumping plays that track.
    let mut j = ended([1, 2, 3]);
    assert_eq!(j.jump_to(0), Ok(1));
    assert_eq!(upcoming(&j), [2]);
}

#[test]
fn an_ended_shuffle_keeps_its_end_when_shuffle_goes_off() {
    for seed in 0..50u64 {
        let mut p = q(0..6);
        p.set_shuffle(true, seed);
        let mut played = vec![p.next_track().unwrap()];
        while let Some(t) = p.next_track() {
            played.push(t);
        }
        let last = played[5];
        let before = played[4];
        p.remove(last as usize).unwrap();
        assert!(p.ended());
        // Added after the end in shuffle: there is only one place for it.
        p.add_to_end(9).unwrap();
        assert_eq!(upcoming(&p), [9]);
        // Off: the list's order, the end after the track it followed.
        p.set_shuffle(false, 0);
        assert!(p.ended(), "seed {seed}");
        let list = ids(&p);
        let at = list.iter().position(|&t| t == before).unwrap();
        assert_eq!(upcoming(&p), list[at + 1..], "seed {seed}");
        // On again: nothing is current, so a round of all of it.
        p.set_shuffle(true, seed);
        assert!(!p.ended());
        assert_eq!(p.upcoming().count(), p.len());
    }
}

// ---- Back in shuffle ----

#[test]
fn back_in_shuffle_after_a_new_round_comes_back_to_where_it_was() {
    for seed in 0..100u64 {
        let mut p = q(0..10);
        p.set_repeat(Repeat::All);
        p.set_shuffle(true, seed);
        for _ in 0..10 {
            p.next_track();
        }
        let last = p.current().unwrap();
        let first = p.next_track().unwrap();
        assert_eq!(p.upcoming().count(), 9, "a new round");
        let b = p.back().unwrap();
        assert_eq!((b.id, b.restarted), (last, false));
        assert_eq!(p.next_track(), Some(first), "seed {seed}");
        // The rest of the round: every other track once.
        let mut rest: Vec<u32> = (0..8).map(|_| p.next_track().unwrap()).collect();
        rest.sort_unstable();
        let want: Vec<u32> = (0..10).filter(|&t| t != first && t != last).collect();
        assert_eq!(rest, want, "seed {seed}");
        assert_eq!(p.upcoming().count(), 0);
    }
}

#[test]
fn back_in_shuffle_after_a_jump_comes_back_to_the_jumped_to_track() {
    for seed in 0..100u64 {
        let mut p = q(0..10);
        p.set_shuffle(true, seed);
        p.next_track();
        let was = p.next_track().unwrap();
        let to = (was + 5) % 10;
        assert_eq!(p.jump_to(to as usize), Ok(to));
        assert_eq!(p.back().map(|b| b.id), Some(was));
        assert_eq!(p.next_track(), Some(to), "seed {seed}");
        let mut rest: Vec<u32> = std::iter::from_fn(|| p.next_track()).collect();
        rest.sort_unstable();
        let want: Vec<u32> = (0..10).filter(|&t| t != was && t != to).collect();
        assert_eq!(rest, want, "seed {seed}");
    }
}

#[test]
fn back_in_shuffle_within_a_round_moves_nothing() {
    let mut p = q(0..10);
    p.set_shuffle(true, 8);
    let order = upcoming(&p);
    for _ in 0..5 {
        p.next_track();
    }
    assert_eq!(p.back().map(|b| b.id), Some(order[3]));
    assert_eq!(p.back().map(|b| b.id), Some(order[2]));
    let rest: Vec<u32> = std::iter::from_fn(|| p.next_track()).collect();
    assert_eq!(rest, order[3..]);
}

// ---- an add in shuffle ----

#[test]
fn an_add_in_shuffle_lands_anywhere_still_to_play() {
    // Eight tracks, the first playing and a "play next" waiting: the new one
    // lands at any of the eight places after the "play next", about as often.
    let mut count = [0u32; 9];
    for seed in 0..4000u64 {
        let mut p = q(0..8);
        p.set_shuffle(true, seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        p.next_track();
        p.play_next(77).unwrap();
        assert_eq!(p.add_to_end(99), Ok(9));
        assert_eq!(ids(&p).last(), Some(&99), "the list shows it at the end");
        let up = upcoming(&p);
        assert_eq!(up[0], 77);
        count[up.iter().position(|&t| t == 99).unwrap()] += 1;
    }
    assert_eq!(count[0], 0);
    for (i, c) in count.iter().enumerate().skip(1) {
        assert!((350..650).contains(c), "place {i}: {c}");
    }
    // The same seed, the same place.
    let place = |seed| {
        let mut p = q(0..8);
        p.set_shuffle(true, seed);
        p.add_to_end(99).unwrap();
        upcoming(&p)
    };
    assert_eq!(place(4), place(4));
}

// ---- repeat one at the end ----

#[test]
fn repeat_one_next_on_the_last_track_goes_round_as_with_all() {
    let mut o = q([1, 2, 3]);
    o.set_repeat(Repeat::One);
    for _ in 0..3 {
        o.next_track();
    }
    assert_eq!(o.track_ended(), Some(3));
    assert_eq!(o.next_track(), Some(1));
    assert_eq!(o.back().map(|b| b.id), Some(3));
    // In shuffle, a new round that does not start on the track just played.
    for seed in 0..100u64 {
        let mut s = q(0..4);
        s.set_repeat(Repeat::One);
        s.set_shuffle(true, seed);
        let round: Vec<u32> = (0..4).map(|_| s.next_track().unwrap()).collect();
        let next = s.next_track().unwrap();
        assert_ne!(next, round[3], "seed {seed}");
        assert_eq!(s.upcoming().count(), 3);
    }
    // Removing the last track while it plays goes round too, as a skip does.
    let mut r = q([1, 2]);
    r.set_repeat(Repeat::One);
    r.next_track();
    r.next_track();
    let rm = r.remove(1).unwrap();
    assert_eq!((rm.was_current, rm.now), (true, Some(1)));
    assert!(!r.ended());
    // And an ended queue with repeat one turned on.
    let mut e = ended([1, 2]);
    e.set_repeat(Repeat::One);
    assert_eq!(e.next_track(), Some(1));
}
