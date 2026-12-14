//! A texture atlas packed in shelves (rows of glyphs of similar height).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Empty pixels left after each rect so linear sampling never bleeds
/// between neighbours.
const GUTTER: u32 = 1;

struct Shelf {
    y: u32,
    height: u32,
    next_x: u32,
}

/// A square atlas `size` pixels wide.
pub struct Atlas {
    size: u32,
    shelves: Vec<Shelf>,
    next_y: u32,
}

impl Atlas {
    pub fn new(size: u32) -> Atlas {
        Atlas { size, shelves: Vec::new(), next_y: 0 }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    /// Reserve a `w`×`h` rect, or `None` if it doesn't fit.
    pub fn insert(&mut self, w: u32, h: u32) -> Option<AtlasRect> {
        if w == 0 || h == 0 || w > self.size || h > self.size {
            return None;
        }
        let size = self.size;
        // First shelf tall enough with room left; glyphs of one font are
        // mostly the same height, so this wastes little.
        if let Some(shelf) =
            self.shelves.iter_mut().find(|s| s.height >= h && s.next_x + w <= size)
        {
            let rect = AtlasRect { x: shelf.next_x, y: shelf.y, w, h };
            shelf.next_x += w + GUTTER;
            return Some(rect);
        }
        if self.next_y + h > size {
            return None;
        }
        let rect = AtlasRect { x: 0, y: self.next_y, w, h };
        self.shelves.push(Shelf { y: self.next_y, height: h, next_x: w + GUTTER });
        self.next_y += h + GUTTER;
        Some(rect)
    }

    pub fn clear(&mut self) {
        self.shelves.clear();
        self.next_y = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlaps(a: AtlasRect, b: AtlasRect) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    #[test]
    fn packs_until_full_then_none() {
        let mut a = Atlas::new(64);
        let rects: Vec<_> = (0..9).map(|_| a.insert(16, 16).expect("should fit")).collect();
        assert_eq!(a.insert(16, 16), None);
        for (i, r) in rects.iter().enumerate() {
            assert!(r.x + r.w <= 64 && r.y + r.h <= 64, "{r:?} out of bounds");
            for s in &rects[i + 1..] {
                assert!(!overlaps(*r, *s), "{r:?} overlaps {s:?}");
            }
        }
    }

    #[test]
    fn rejects_rect_larger_than_atlas() {
        assert_eq!(Atlas::new(64).insert(65, 1), None);
    }

    #[test]
    fn zero_sized_rect_is_rejected() {
        assert_eq!(Atlas::new(64).insert(0, 5), None);
    }

    #[test]
    fn clear_makes_room_again() {
        let mut a = Atlas::new(64);
        while a.insert(16, 16).is_some() {}
        a.clear();
        assert!(a.insert(16, 16).is_some());
    }

    #[test]
    fn shorter_glyphs_share_a_taller_shelf() {
        let mut a = Atlas::new(64);
        let tall = a.insert(10, 20).unwrap();
        let short = a.insert(10, 8).unwrap();
        assert_eq!(tall.y, short.y);
    }
}
