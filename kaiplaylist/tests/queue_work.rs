//! What the queue asks the allocator for, per thread.

use kaiplaylist::{MAX_TRACKS, Queue, QueueError, Repeat};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n.saturating_sub(l.size())));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn counted<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.with(Cell::get);
    let out = f();
    (out, ASKED.with(Cell::get) - before)
}

#[test]
fn a_full_queue_refuses_before_it_allocates_and_playing_is_cheap() {
    let mut q = Queue::new();
    let (_, grown) = counted(|| {
        for i in 0..MAX_TRACKS as u32 {
            q.add_to_end(i).unwrap();
        }
    });
    // Two vectors of 16-byte entries, doubling: well under 4x their size.
    assert!(grown < 4 * 2 * 16 * MAX_TRACKS, "{grown}");
    let (r, asked) = counted(|| q.add_to_end(0));
    assert_eq!(r, Err(QueueError::Full));
    assert_eq!(asked, 0);
    let (r, asked) = counted(|| q.play_next(0));
    assert_eq!(r, Err(QueueError::Full));
    assert_eq!(asked, 0);
    // A shuffle makes one list of the tracks and one order, once.
    let (_, asked) = counted(|| q.set_shuffle(true, 1));
    assert!(asked <= 2 * 16 * MAX_TRACKS + 4096, "{asked}");
    // Next costs nothing but the history's growth, bounded by its cap.
    let (_, asked) = counted(|| {
        for _ in 0..1000 {
            q.next_track();
        }
    });
    assert!(asked <= 8 * 512, "{asked}");
    let (_, asked) = counted(|| {
        for _ in 0..300 {
            q.back();
        }
    });
    assert_eq!(asked, 0);
    q.set_repeat(Repeat::One);
    let (_, asked) = counted(|| {
        for _ in 0..10_000 {
            q.track_ended();
        }
    });
    assert_eq!(asked, 0);
}

#[test]
fn a_move_and_back_across_a_shuffled_round_ask_for_nothing() {
    let mut q = Queue::new();
    for i in 0..1000 {
        q.add_to_end(i).unwrap();
    }
    q.next_track();
    for i in 0..10 {
        q.play_next(5000 + i).unwrap();
    }
    // Moves work out what is waiting in place.
    let (_, asked) = counted(|| {
        for i in 0..500 {
            q.move_track(i * 7 % 1010, i * 13 % 1010).unwrap();
        }
    });
    assert_eq!(asked, 0);
    // Back after a new round moves the track in the order, in place.
    q.set_shuffle(true, 3);
    q.set_repeat(Repeat::All);
    while q.upcoming().next().is_some() {
        q.next_track();
    }
    q.next_track();
    let (_, asked) = counted(|| {
        assert!(q.back().is_some_and(|b| !b.restarted));
        q.next_track();
    });
    assert_eq!(asked, 0);
}
