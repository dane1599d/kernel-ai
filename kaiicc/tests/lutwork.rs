//! What a LUT transform costs, and that nothing a file says changes it:
//! a counting allocator totals what the running thread asks for (per thread,
//! so the harness's own threads cannot add to it).

mod common;
mod lutkit;
use common::*;
use kaiicc::{Error, Profile, Transform};
use lutkit::*;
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

fn lut16(grid: usize) -> Vec<u8> {
    let id = ramp16(2);
    let clut = clut_of(grid, &|c| c.map(|v| (v * 65535.0).round() as u16));
    rgb_lut(
        mft2(
            3,
            grid as u8,
            &[id.clone(), id.clone(), id.clone()],
            &clut,
            &[id.clone(), id.clone(), id],
        ),
        *b"XYZ ",
    )
}

#[test]
fn a_lut_transform_costs_its_clut_and_a_few_tables() {
    // By value it is the matrix transform's 9.8 KB and a pointer.
    let size = std::mem::size_of::<Transform>();
    assert!((9_700..9_800).contains(&size), "{size}");
    for grid in [17usize, 33, 65] {
        let p = lut16(grid);
        let (t, asked) = counted(|| Profile::parse(&p, &limits()).unwrap().to_srgb().unwrap());
        let clut = grid * grid * grid * 3 * 2;
        // The CLUT as u16, 768 cells of 16 bytes, three output tables of 2
        // entries, the pipeline's own struct: under 16 KiB beyond the CLUT.
        assert!(
            asked >= clut && asked < clut + 16 * 1024,
            "grid {grid}: {asked} for a CLUT of {clut}"
        );
        // Applying it asks for nothing.
        let mut px = vec![7u8; 4 * 4096];
        let (r, applied) = counted(|| t.apply(&mut px));
        assert_eq!((r, applied), (Ok(()), 0));
    }
}

#[test]
fn an_mab_costs_its_clut_and_the_tabulated_curves() {
    let g = 9usize;
    let id = clut_of(g, &|c| c.map(|v| (v * 65535.0).round() as u16));
    let k = [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 0.5]];
    let m = Mab {
        inputs: 3,
        outputs: 3,
        b: three(srgb_trc()),
        matrix: mab_matrix(k, [0.0; 3]),
        m: three(srgb_trc()),
        clut: mab_clut(&[g as u8; 3], 2, &id),
        a: three(srgb_trc()),
        ..Mab::default()
    };
    let p = rgb_lut(m.bytes(), *b"XYZ ");
    let (t, asked) = counted(|| Profile::parse(&p, &limits()).unwrap().to_srgb().unwrap());
    let clut = g * g * g * 3 * 2;
    // Two tabulated curve sets (3 x 4097 x 2 bytes each) and the cells.
    let tables = 2 * 3 * 4097 * 2;
    assert!(
        asked >= clut + tables && asked < clut + tables + 16 * 1024,
        "{asked}"
    );
    let mut px = vec![200u8; 4 * 4096];
    assert_eq!(counted(|| t.apply(&mut px)), (Ok(()), 0));
}

#[test]
fn what_a_file_claims_costs_nothing_until_it_is_held() {
    // A grid of 255 on a tiny tag, a CLUT of 49 million entries: refused
    // before anything is made.
    let mut d = lut16(5);
    let at = d.windows(4).position(|w| w == b"mft2").unwrap();
    d[at + 10] = 255;
    let (r, asked) = counted(|| Profile::parse(&d, &limits()).map(|p| p.to_srgb().map(|_| ())));
    let parse_and_tags = asked;
    assert!(matches!(r.unwrap(), Err(Error::TagShort(_))));
    // The profile's tag list, not the LUT, is all that was asked for.
    assert!(parse_and_tags < 1024, "{parse_and_tags}");
    // A ceiling that is not met is the same.
    let tiny = kaiicc::Limits {
        max_clut: 100,
        ..limits()
    };
    let p = lut16(9);
    let (r, asked) = counted(|| Profile::parse(&p, &tiny).unwrap().to_srgb().map(|_| ()));
    assert_eq!(r, Err(Error::TooBig(kaiicc::Ceiling::Clut)));
    assert!(asked < 1024, "{asked}");
}

#[test]
fn an_mab_is_checked_whole_before_anything_is_made() {
    let g = 9usize;
    let id = clut_of(g, &|c| c.map(|v| (v * 65535.0).round() as u16));
    let k = [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 0.5]];
    let full = Mab {
        inputs: 3,
        outputs: 3,
        b: three(srgb_trc()),
        matrix: mab_matrix(k, [0.0; 3]),
        m: three(srgb_trc()),
        clut: mab_clut(&[g as u8; 3], 2, &id),
        a: three(srgb_trc()),
        ..Mab::default()
    };
    let len = full.bytes().len() as u32;
    let parse = |m: &Mab, l: &kaiicc::Limits| {
        let p = rgb_lut(m.bytes(), *b"XYZ ");
        counted(|| Profile::parse(&p, l).unwrap().to_srgb().map(|_| ()))
    };
    // M curves and a matrix that would be tabulated, then a CLUT over the
    // ceiling, one claimed past the tag, one of a precision that is not, and a
    // matrix offset past the end: refused, and none of it paid for.
    let tight = kaiicc::Limits {
        max_clut: 100,
        ..limits()
    };
    let (r, asked) = parse(&full, &tight);
    assert_eq!(r, Err(Error::TooBig(kaiicc::Ceiling::Clut)));
    assert!(asked < 1024, "ceiling: {asked}");
    let huge = Mab {
        clut: mab_clut(&[255, 255, 255], 2, &[0; 8]),
        ..full.clone()
    };
    let (r, asked) = parse(&huge, &limits());
    assert!(matches!(r, Err(Error::TagShort(_))));
    assert!(asked < 1024, "past the tag: {asked}");
    let prec = Mab {
        clut: mab_clut(&[g as u8; 3], 3, &id),
        ..full.clone()
    };
    let (r, asked) = parse(&prec, &limits());
    assert_eq!(r, Err(Error::Lut(kaiicc::LutFault::Precision)));
    assert!(asked < 1024, "precision: {asked}");
    let mut late = full.clone();
    late.over[1] = Some(len - 4);
    let (r, asked) = parse(&late, &limits());
    assert_eq!(r, Err(Error::Lut(kaiicc::LutFault::Offset)));
    assert!(asked < 1024, "matrix offset: {asked}");
    // And the good one pays for its tables, the CLUT included.
    let (r, asked) = parse(&full, &limits());
    assert_eq!(r, Ok(()));
    assert!(asked > g * g * g * 3 * 2 + 2 * 3 * 4097 * 2);
}

#[test]
fn a_lut8_with_an_xyz_pcs_is_refused_from_its_header() {
    // A lut8 holds no XYZ: refused before its cell and table vectors (about
    // 15 KB) are built, however big its CLUT is.
    let id = vec![ramp8(), ramp8(), ramp8()];
    for grid in [2usize, 17, 33, 65] {
        let clut = vec![0u8; grid * grid * grid * 3];
        let d = rgb_lut(mft1(3, grid as u8, &id, &clut, &id), *b"XYZ ");
        let (r, asked) = counted(|| Profile::parse(&d, &limits()).map(|p| p.to_srgb().map(|_| ())));
        assert_eq!(
            r.unwrap(),
            Err(Error::Lut(kaiicc::LutFault::Pcs)),
            "grid {grid}"
        );
        assert!(asked < 1024, "grid {grid}: {asked}");
    }
    // The same table with a Lab PCS is read, and does build them.
    let clut = vec![0u8; 17 * 17 * 17 * 3];
    let d = rgb_lut(mft1(3, 17, &id, &clut, &id), *b"Lab ");
    let (r, asked) = counted(|| Profile::parse(&d, &limits()).unwrap().to_srgb().map(|_| ()));
    assert_eq!(r, Ok(()));
    assert!(asked >= clut.len() + 12 * 1024, "{asked}");
}
