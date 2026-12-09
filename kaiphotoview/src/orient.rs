//! The eight turns of a picture: a mirror (or not) and then a rotation by a
//! whole number of quarter turns clockwise, the way Exif names them.

/// How an image is turned to be seen upright: mirrored left to right first
/// when `mirror`, then rotated `quarters` times 90 degrees clockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orientation {
    quarters: u8,
    mirror: bool,
}

impl Orientation {
    /// As stored: Exif 1.
    pub const NORMAL: Orientation = Orientation {
        quarters: 0,
        mirror: false,
    };

    /// Exif orientation 1 to 8 (TIFF tag 0x0112); 0, 9 and the rest are
    /// none: a viewer shows such a picture as stored.
    pub const fn from_exif(value: u32) -> Option<Orientation> {
        let (quarters, mirror) = match value {
            1 => (0, false),
            2 => (0, true),
            3 => (2, false),
            4 => (2, true),
            5 => (3, true),
            6 => (1, false),
            7 => (1, true),
            8 => (3, false),
            _ => return None,
        };
        Some(Orientation { quarters, mirror })
    }

    /// The Exif number of this turn, 1 to 8.
    pub const fn to_exif(self) -> u8 {
        match (self.quarters, self.mirror) {
            (0, false) => 1,
            (0, true) => 2,
            (2, false) => 3,
            (2, true) => 4,
            (3, true) => 5,
            (1, false) => 6,
            (1, true) => 7,
            _ => 8,
        }
    }

    /// Turned a further `n` quarter turns clockwise (any `n`, either way).
    pub const fn rotated(self, n: i32) -> Orientation {
        Orientation {
            quarters: (self.quarters as i32 + n.rem_euclid(4)).rem_euclid(4) as u8,
            mirror: self.mirror,
        }
    }

    /// The quarter turns clockwise after the mirror, 0 to 3.
    pub const fn quarters(self) -> u8 {
        self.quarters
    }

    pub const fn mirrored(self) -> bool {
        self.mirror
    }

    /// Whether the picture's width and height swap on the screen.
    pub const fn swaps(self) -> bool {
        self.quarters % 2 == 1
    }

    /// The size on the screen of a `w` x `h` image.
    pub const fn size(self, w: u32, h: u32) -> (u32, u32) {
        if self.swaps() { (h, w) } else { (w, h) }
    }

    /// Where the stored pixel (`x`, `y`) of a `w` x `h` image lands on the
    /// screen's grid, `size(w, h)` big; the pixel is outside it if it was.
    pub const fn map(self, w: u32, h: u32, x: u32, y: u32) -> (u32, u32) {
        // Mirror first, then each quarter turn clockwise: (x, y) in a
        // w x h grid goes to (h - 1 - y, x) in an h x w one.
        let (mut w, mut h, mut x, mut y) = (w, h, x, y);
        if self.mirror {
            x = w.wrapping_sub(1).wrapping_sub(x);
        }
        let mut q = self.quarters;
        while q > 0 {
            let (nx, ny) = (h.wrapping_sub(1).wrapping_sub(y), x);
            (w, h, x, y) = (h, w, nx, ny);
            q -= 1;
        }
        (x, y)
    }
}
