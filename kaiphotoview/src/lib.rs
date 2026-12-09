//! The Photos viewer's view model (P6 plan M-2): where the image sits in the
//! window and how it is turned, as integer arithmetic over sizes. Nothing
//! here holds or draws a pixel.
//!
//! - [`View`]: the image's size, its orientation, the window, and the zoom and
//!   position: fit, 100%, zoom steps of 1.25x anchored at the pointer from 1%
//!   to 3200%, a pan clamped so the image never leaves the window entirely,
//!   and the rectangle the image fills in window coordinates.
//! - [`Orientation`]: Exif orientations 1 to 8 (passed in as a number) and
//!   90-degree steps, composed as the eight mirror-and-rotate turns they are.
//! - [`folder`]: next and previous through a sorted list, which still works
//!   when the current file is no longer in it.
//!
//! Zoom is a whole number of millionths (`ONE` is 100%), so a zoom is exact
//! and the same on every machine. Every function is total: a 0x0 image or
//! window, a 1x65535 image, a zoom past either end, an orientation of 0 or 9
//! and an empty folder give a value, never a panic.
//!
//! `no_std`, no alloc, no dependencies.

#![no_std]

pub mod folder;
mod orient;
mod view;

pub use orient::Orientation;
pub use view::{KEEP, MAX_ZOOM, MIN_ZOOM, ONE, Rect, View};
