// Ported from pixman (MIT-style notices, see LICENSES/pixman-MIT.txt):
//   pixman/pixman-region.c (the pixman_region32_* API declared in pixman.h)
//
// Native Rust implementation of the pixman 32-bit region API (API per pixman.h:
// pixman_region32_t, pixman_box32_t and the pixman_region32_* functions). It
// reimplements pixman's algorithms (y-x banded rectangle lists built by
// pixman_op with the union/intersect/subtract band operators and band
// coalescing), so results, including the iteration order of rectangles and the
// extents of empty results, match pixman's.
//
// Allocation failure ("broken" regions, PIXREGION_NAR) cannot happen here and is
// not modeled; `init_rects` builds the region by successive unions instead of
// pixman's `validate`, which yields the same canonical banded form; the
// destination of every operation is `self` (the region is always both
// destination and first operand).

/// `pixman_box32_t`: a half-open rectangle `[x1, x2) x [y1, y2)`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PixmanBox32 {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

impl PixmanBox32 {
    pub const fn new(x1: i32, y1: i32, x2: i32, y2: i32) -> PixmanBox32 {
        PixmanBox32 { x1, y1, x2, y2 }
    }
}

/// The `data` member of `pixman_region32_t`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RegionData {
    /// `data == NULL`: the region is exactly `extents`.
    Single,
    /// A rectangle list; empty is `pixman_region_empty_data`.
    Rects(Vec<PixmanBox32>),
}

/// `pixman_region32_t`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PixmanRegion32 {
    extents: PixmanBox32,
    data: RegionData,
}

const EMPTY_BOX: PixmanBox32 = PixmanBox32 {
    x1: 0,
    y1: 0,
    x2: 0,
    y2: 0,
};
const REGION_MIN: i64 = i32::MIN as i64;
const REGION_MAX: i64 = i32::MAX as i64;

#[inline]
fn good_rect(r: &PixmanBox32) -> bool {
    r.x1 < r.x2 && r.y1 < r.y2
}

#[inline]
fn bad_rect(r: &PixmanBox32) -> bool {
    r.x1 > r.x2 || r.y1 > r.y2
}

/// EXTENTCHECK: true iff the two boxes overlap.
#[inline]
fn extent_check(r1: &PixmanBox32, r2: &PixmanBox32) -> bool {
    r1.x2 > r2.x1 && r1.x1 < r2.x2 && r1.y2 > r2.y1 && r1.y1 < r2.y2
}

/// SUBSUMES: true iff r1 contains r2.
#[inline]
fn subsumes(r1: &PixmanBox32, r2: &PixmanBox32) -> bool {
    r1.x1 <= r2.x1 && r1.x2 >= r2.x2 && r1.y1 <= r2.y1 && r1.y2 >= r2.y2
}

/// INBOX
#[inline]
fn in_box(r: &PixmanBox32, x: i32, y: i32) -> bool {
    r.x2 > x && r.x1 <= x && r.y2 > y && r.y1 <= y
}

/// `_pixman_log_error`: pixman prints this to stderr in debug builds only.
fn log_error(function: &str, message: &str) {
    if cfg!(debug_assertions) {
        eprintln!("*** BUG ***\nIn {function}: {message}");
    }
}

type OverlapFn = fn(&mut Vec<PixmanBox32>, &[PixmanBox32], &[PixmanBox32], i32, i32);

/// FIND_BAND: the end of the band starting at `start`.
fn find_band(rects: &[PixmanBox32], start: usize) -> usize {
    let y1 = rects[start].y1;
    let mut end = start + 1;
    while end != rects.len() && rects[end].y1 == y1 {
        end += 1;
    }
    end
}

/// pixman_coalesce: merges the band at `cur_start` into the previous band
/// when they are adjacent and have the same x spans. Returns the start of the
/// band that later bands must be compared with.
fn coalesce(rects: &mut Vec<PixmanBox32>, prev_start: usize, cur_start: usize) -> usize {
    let num_rects = cur_start - prev_start;
    debug_assert_eq!(num_rects, rects.len() - cur_start);

    if num_rects == 0 {
        return cur_start;
    }

    if rects[prev_start].y2 != rects[cur_start].y1 {
        return cur_start;
    }

    let y2 = rects[cur_start].y2;
    for i in 0..num_rects {
        let (p, c) = (rects[prev_start + i], rects[cur_start + i]);
        if p.x1 != c.x1 || p.x2 != c.x2 {
            return cur_start;
        }
    }

    rects.truncate(cur_start);
    for r in &mut rects[prev_start..cur_start] {
        r.y2 = y2;
    }

    prev_start
}

/// COALESCE
#[inline]
fn coalesce_step(rects: &mut Vec<PixmanBox32>, prev_band: &mut usize, cur_band: usize) {
    if cur_band - *prev_band == rects.len() - cur_band {
        *prev_band = coalesce(rects, *prev_band, cur_band);
    } else {
        *prev_band = cur_band;
    }
}

/// pixman_region_append_non_o
fn append_non_o(out: &mut Vec<PixmanBox32>, r: &[PixmanBox32], y1: i32, y2: i32) {
    debug_assert!(y1 < y2);
    debug_assert!(!r.is_empty());
    for b in r {
        out.push(PixmanBox32::new(b.x1, y1, b.x2, y2));
    }
}

/// pixman_region_union_o
fn union_o(out: &mut Vec<PixmanBox32>, r1: &[PixmanBox32], r2: &[PixmanBox32], y1: i32, y2: i32) {
    debug_assert!(y1 < y2);
    let (mut i1, mut i2) = (0usize, 0usize);
    let (x1, x2);

    // Start off current rectangle
    if r1[0].x1 < r2[0].x1 {
        x1 = r1[0].x1;
        x2 = r1[0].x2;
        i1 += 1;
    } else {
        x1 = r2[0].x1;
        x2 = r2[0].x2;
        i2 += 1;
    }
    let (mut x1, mut x2) = (x1, x2);

    let mut merge = |r: &PixmanBox32, out: &mut Vec<PixmanBox32>| {
        if r.x1 <= x2 {
            // Merge with current rectangle
            if x2 < r.x2 {
                x2 = r.x2;
            }
        } else {
            // Add current rectangle, start new one
            out.push(PixmanBox32::new(x1, y1, x2, y2));
            x1 = r.x1;
            x2 = r.x2;
        }
    };

    while i1 != r1.len() && i2 != r2.len() {
        if r1[i1].x1 < r2[i2].x1 {
            merge(&r1[i1], out);
            i1 += 1;
        } else {
            merge(&r2[i2], out);
            i2 += 1;
        }
    }

    // Finish off whoever (if any) is left
    if i1 != r1.len() {
        for r in &r1[i1..] {
            merge(r, out);
        }
    } else if i2 != r2.len() {
        for r in &r2[i2..] {
            merge(r, out);
        }
    }

    // Add current rectangle
    out.push(PixmanBox32::new(x1, y1, x2, y2));
}

/// pixman_region_intersect_o
fn intersect_o(
    out: &mut Vec<PixmanBox32>,
    r1: &[PixmanBox32],
    r2: &[PixmanBox32],
    y1: i32,
    y2: i32,
) {
    debug_assert!(y1 < y2);
    let (mut i1, mut i2) = (0usize, 0usize);

    loop {
        let x1 = r1[i1].x1.max(r2[i2].x1);
        let x2 = r1[i1].x2.min(r2[i2].x2);

        if x1 < x2 {
            out.push(PixmanBox32::new(x1, y1, x2, y2));
        }

        if r1[i1].x2 == x2 {
            i1 += 1;
        }
        if r2[i2].x2 == x2 {
            i2 += 1;
        }

        if i1 == r1.len() || i2 == r2.len() {
            break;
        }
    }
}

/// pixman_region_subtract_o
fn subtract_o(
    out: &mut Vec<PixmanBox32>,
    r1: &[PixmanBox32],
    r2: &[PixmanBox32],
    y1: i32,
    y2: i32,
) {
    debug_assert!(y1 < y2);
    let (mut i1, mut i2) = (0usize, 0usize);
    let mut x1 = r1[0].x1;

    loop {
        if r2[i2].x2 <= x1 {
            // Subtrahend entirely to left of minuend: go to next subtrahend.
            i2 += 1;
        } else if r2[i2].x1 <= x1 {
            // Subtrahend precedes minuend: nuke left edge of minuend.
            x1 = r2[i2].x2;
            if x1 >= r1[i1].x2 {
                // Minuend completely covered: advance to next minuend and
                // reset left fence to edge of new minuend.
                i1 += 1;
                if i1 != r1.len() {
                    x1 = r1[i1].x1;
                }
            } else {
                // Subtrahend now used up since it doesn't extend beyond minuend
                i2 += 1;
            }
        } else if r2[i2].x1 < r1[i1].x2 {
            // Left part of subtrahend covers part of minuend: add uncovered
            // part of minuend to region and skip to next subtrahend.
            debug_assert!(x1 < r2[i2].x1);
            out.push(PixmanBox32::new(x1, y1, r2[i2].x1, y2));

            x1 = r2[i2].x2;
            if x1 >= r1[i1].x2 {
                // Minuend used up: advance to new...
                i1 += 1;
                if i1 != r1.len() {
                    x1 = r1[i1].x1;
                }
            } else {
                // Subtrahend used up
                i2 += 1;
            }
        } else {
            // Minuend used up: add any remaining piece before advancing.
            if r1[i1].x2 > x1 {
                out.push(PixmanBox32::new(x1, y1, r1[i1].x2, y2));
            }
            i1 += 1;
            if i1 != r1.len() {
                x1 = r1[i1].x1;
            }
        }

        if i1 == r1.len() || i2 == r2.len() {
            break;
        }
    }

    // Add remaining minuend rectangles to region.
    while i1 != r1.len() {
        debug_assert!(x1 < r1[i1].x2);
        out.push(PixmanBox32::new(x1, y1, r1[i1].x2, y2));
        i1 += 1;
        if i1 != r1.len() {
            x1 = r1[i1].x1;
        }
    }
}

/// pixman_op: applies `overlap` to every band where both regions have
/// rectangles and copies the bands where only one has them (when asked to),
/// coalescing adjacent identical bands. Both regions must be non-empty.
fn pixman_op(
    reg1: &PixmanRegion32,
    reg2: &PixmanRegion32,
    overlap: OverlapFn,
    append_non1: bool,
    append_non2: bool,
) -> Vec<PixmanBox32> {
    let rs1 = reg1.rectangles();
    let rs2 = reg2.rectangles();
    let (r1_end, r2_end) = (rs1.len(), rs2.len());
    let (mut r1, mut r2) = (0usize, 0usize);

    let mut out: Vec<PixmanBox32> = Vec::with_capacity(r1_end.max(r2_end) * 2);

    let mut ybot = rs1[0].y1.min(rs2[0].y1);
    let mut prev_band = 0usize;

    loop {
        let r1y1 = rs1[r1].y1;
        let r1_band_end = find_band(rs1, r1);
        let r2y1 = rs2[r2].y1;
        let r2_band_end = find_band(rs2, r2);

        let ytop = if r1y1 < r2y1 {
            if append_non1 {
                let top = r1y1.max(ybot);
                let bot = rs1[r1].y2.min(r2y1);
                if top != bot {
                    let cur_band = out.len();
                    append_non_o(&mut out, &rs1[r1..r1_band_end], top, bot);
                    coalesce_step(&mut out, &mut prev_band, cur_band);
                }
            }
            r2y1
        } else if r2y1 < r1y1 {
            if append_non2 {
                let top = r2y1.max(ybot);
                let bot = rs2[r2].y2.min(r1y1);
                if top != bot {
                    let cur_band = out.len();
                    append_non_o(&mut out, &rs2[r2..r2_band_end], top, bot);
                    coalesce_step(&mut out, &mut prev_band, cur_band);
                }
            }
            r1y1
        } else {
            r1y1
        };

        ybot = rs1[r1].y2.min(rs2[r2].y2);
        if ybot > ytop {
            let cur_band = out.len();
            overlap(
                &mut out,
                &rs1[r1..r1_band_end],
                &rs2[r2..r2_band_end],
                ytop,
                ybot,
            );
            coalesce_step(&mut out, &mut prev_band, cur_band);
        }

        if rs1[r1].y2 == ybot {
            r1 = r1_band_end;
        }
        if rs2[r2].y2 == ybot {
            r2 = r2_band_end;
        }

        if r1 == r1_end || r2 == r2_end {
            break;
        }
    }

    if r1 != r1_end && append_non1 {
        let r1y1 = rs1[r1].y1;
        let r1_band_end = find_band(rs1, r1);
        let cur_band = out.len();
        append_non_o(&mut out, &rs1[r1..r1_band_end], r1y1.max(ybot), rs1[r1].y2);
        coalesce_step(&mut out, &mut prev_band, cur_band);
        // Just append the rest of the boxes
        out.extend_from_slice(&rs1[r1_band_end..]);
    } else if r2 != r2_end && append_non2 {
        let r2y1 = rs2[r2].y1;
        let r2_band_end = find_band(rs2, r2);
        let cur_band = out.len();
        append_non_o(&mut out, &rs2[r2..r2_band_end], r2y1.max(ybot), rs2[r2].y2);
        coalesce_step(&mut out, &mut prev_band, cur_band);
        out.extend_from_slice(&rs2[r2_band_end..]);
    }

    out
}

impl Default for PixmanRegion32 {
    fn default() -> Self {
        PixmanRegion32::new()
    }
}

impl PixmanRegion32 {
    /// `pixman_region32_init`
    pub const fn new() -> PixmanRegion32 {
        PixmanRegion32 {
            extents: EMPTY_BOX,
            data: RegionData::Rects(Vec::new()),
        }
    }

    /// `pixman_region32_init_rect`. `x + width` wraps as in C.
    pub fn new_rect(x: i32, y: i32, width: u32, height: u32) -> PixmanRegion32 {
        let extents = PixmanBox32::new(
            x,
            y,
            x.wrapping_add(width as i32),
            y.wrapping_add(height as i32),
        );

        if !good_rect(&extents) {
            if bad_rect(&extents) {
                log_error("pixman_region32_init_rect", "Invalid rectangle passed");
            }
            return PixmanRegion32::new();
        }

        PixmanRegion32 {
            extents,
            data: RegionData::Single,
        }
    }

    /// `pixman_region32_init_rects`
    pub fn new_rects(boxes: &[PixmanBox32]) -> PixmanRegion32 {
        // if it's 1, then we just want to set the extents, so call the
        // existing method.
        if boxes.len() == 1 {
            let b = boxes[0];
            return PixmanRegion32::new_rect(
                b.x1,
                b.y1,
                b.x2.wrapping_sub(b.x1) as u32,
                b.y2.wrapping_sub(b.y1) as u32,
            );
        }

        let mut region = PixmanRegion32::new();

        if boxes.is_empty() {
            return region;
        }

        // Eliminate empty and malformed rectangles
        let rects: Vec<PixmanBox32> = boxes
            .iter()
            .copied()
            .filter(|b| !(b.x1 >= b.x2 || b.y1 >= b.y2))
            .collect();

        // If eliminating empty rectangles caused there to be only 0 or 1
        // rectangles, deal with that.
        if rects.is_empty() {
            return region;
        }

        if rects.len() == 1 {
            region.extents = rects[0];
            region.data = RegionData::Single;
            return region;
        }

        // Successive unions give pixman's canonical form.
        for r in &rects {
            let single = PixmanRegion32 {
                extents: *r,
                data: RegionData::Single,
            };
            region.union(&single);
        }

        region
    }

    /// `pixman_region32_copy(self, src)`
    pub fn copy_from(&mut self, src: &PixmanRegion32) {
        self.extents = src.extents;
        self.data = src.data.clone();
    }

    /// `pixman_region32_clear`
    pub fn clear(&mut self) {
        self.extents = EMPTY_BOX;
        self.data = RegionData::Rects(Vec::new());
    }

    /// PIXREGION_NIL
    fn is_nil(&self) -> bool {
        matches!(&self.data, RegionData::Rects(r) if r.is_empty())
    }

    /// `pixman_region32_not_empty`
    pub fn not_empty(&self) -> bool {
        !self.is_nil()
    }

    /// `pixman_region32_n_rects`
    pub fn n_rects(&self) -> usize {
        self.rectangles().len()
    }

    /// `pixman_region32_rectangles`: the rectangles in pixman's y-x banded order.
    pub fn rectangles(&self) -> &[PixmanBox32] {
        match &self.data {
            RegionData::Single => std::slice::from_ref(&self.extents),
            RegionData::Rects(r) => r,
        }
    }

    /// `pixman_region32_extents`
    pub fn extents(&self) -> PixmanBox32 {
        self.extents
    }

    /// The end of pixman_op: store the result rectangles.
    fn set_op_result(&mut self, rects: Vec<PixmanBox32>) {
        match rects.len() {
            0 => self.data = RegionData::Rects(Vec::new()),
            1 => {
                self.extents = rects[0];
                self.data = RegionData::Single;
            }
            _ => self.data = RegionData::Rects(rects),
        }
    }

    /// pixman_set_extents
    fn set_extents(&mut self) {
        let RegionData::Rects(rects) = &self.data else {
            return;
        };

        let Some(last) = rects.last() else {
            self.extents.x2 = self.extents.x1;
            self.extents.y2 = self.extents.y1;
            return;
        };

        let first = rects[0];
        let mut extents = PixmanBox32::new(first.x1, first.y1, last.x2, last.y2);
        debug_assert!(extents.y1 < extents.y2);

        for b in rects {
            if b.x1 < extents.x1 {
                extents.x1 = b.x1;
            }
            if b.x2 > extents.x2 {
                extents.x2 = b.x2;
            }
        }
        self.extents = extents;
    }

    /// `pixman_region32_union(self, self, reg2)`
    pub fn union(&mut self, reg2: &PixmanRegion32) {
        // Region 1 and 2 are the same: impossible here (borrow rules).

        // Region 1 is empty
        if self.is_nil() {
            self.copy_from(reg2);
            return;
        }

        // Region 2 is empty
        if reg2.is_nil() {
            return;
        }

        // Region 1 completely subsumes region 2
        if matches!(self.data, RegionData::Single) && subsumes(&self.extents, &reg2.extents) {
            return;
        }

        // Region 2 completely subsumes region 1
        if matches!(reg2.data, RegionData::Single) && subsumes(&reg2.extents, &self.extents) {
            self.copy_from(reg2);
            return;
        }

        let rects = pixman_op(self, reg2, union_o, true, true);
        let extents = PixmanBox32::new(
            self.extents.x1.min(reg2.extents.x1),
            self.extents.y1.min(reg2.extents.y1),
            self.extents.x2.max(reg2.extents.x2),
            self.extents.y2.max(reg2.extents.y2),
        );
        self.set_op_result(rects);
        self.extents = extents;
    }

    /// `pixman_region32_union_rect(self, self, x, y, width, height)`
    pub fn union_rect(&mut self, x: i32, y: i32, width: u32, height: u32) {
        let extents = PixmanBox32::new(
            x,
            y,
            x.wrapping_add(width as i32),
            y.wrapping_add(height as i32),
        );

        if !good_rect(&extents) {
            if bad_rect(&extents) {
                log_error("pixman_region32_union_rect", "Invalid rectangle passed");
            }
            return;
        }

        let region = PixmanRegion32 {
            extents,
            data: RegionData::Single,
        };
        self.union(&region);
    }

    /// `pixman_region32_intersect(self, self, reg2)`
    pub fn intersect(&mut self, reg2: &PixmanRegion32) {
        // check for trivial reject
        if self.is_nil() || reg2.is_nil() || !extent_check(&self.extents, &reg2.extents) {
            // Covers about 20% of all cases
            self.extents.x2 = self.extents.x1;
            self.extents.y2 = self.extents.y1;
            self.data = RegionData::Rects(Vec::new());
        } else if matches!(self.data, RegionData::Single) && matches!(reg2.data, RegionData::Single)
        {
            // Covers about 80% of cases that aren't trivially rejected
            self.extents.x1 = self.extents.x1.max(reg2.extents.x1);
            self.extents.y1 = self.extents.y1.max(reg2.extents.y1);
            self.extents.x2 = self.extents.x2.min(reg2.extents.x2);
            self.extents.y2 = self.extents.y2.min(reg2.extents.y2);
            self.data = RegionData::Single;
        } else if matches!(reg2.data, RegionData::Single) && subsumes(&reg2.extents, &self.extents)
        {
            // copy of reg1: nothing to do
        } else if matches!(self.data, RegionData::Single) && subsumes(&self.extents, &reg2.extents)
        {
            self.copy_from(reg2);
        } else {
            // General purpose intersection
            let rects = pixman_op(self, reg2, intersect_o, false, false);
            self.set_op_result(rects);
            self.set_extents();
        }
    }

    /// `pixman_region32_intersect_rect(self, self, x, y, width, height)`
    pub fn intersect_rect(&mut self, x: i32, y: i32, width: u32, height: u32) {
        let region = PixmanRegion32 {
            extents: PixmanBox32::new(
                x,
                y,
                x.wrapping_add(width as i32),
                y.wrapping_add(height as i32),
            ),
            data: RegionData::Single,
        };
        self.intersect(&region);
    }

    /// `pixman_region32_subtract(self, self, reg_s)`
    pub fn subtract(&mut self, reg_s: &PixmanRegion32) {
        // check for trivial rejects
        if self.is_nil() || reg_s.is_nil() || !extent_check(&self.extents, &reg_s.extents) {
            return;
        }
        // reg_m == reg_s: impossible here (borrow rules).

        // Add those rectangles in region 1 that aren't in region 2, do yucky
        // subtraction for overlaps, and just throw away rectangles in region
        // 2 that aren't in region 1
        let rects = pixman_op(self, reg_s, subtract_o, true, false);
        self.set_op_result(rects);
        self.set_extents();
    }

    /// `pixman_region32_inverse(self, self, inv_rect)`
    pub fn inverse(&mut self, inv_rect: &PixmanBox32) {
        // check for trivial rejects
        if self.is_nil() || !extent_check(inv_rect, &self.extents) {
            self.extents = *inv_rect;
            self.data = RegionData::Single;
            return;
        }

        // Add those rectangles in region 1 that aren't in region 2, do yucky
        // subtraction for overlaps, and just throw away rectangles in region
        // 2 that aren't in region 1
        let inv_reg = PixmanRegion32 {
            extents: *inv_rect,
            data: RegionData::Single,
        };
        let rects = pixman_op(&inv_reg, self, subtract_o, true, false);
        self.set_op_result(rects);
        self.set_extents();
    }

    /// `pixman_region32_translate`: coordinates that leave the 32-bit range
    /// are clipped, as pixman does.
    pub fn translate(&mut self, x: i32, y: i32) {
        let (x, y) = (x as i64, y as i64);
        let e = self.extents;
        let x1 = e.x1 as i64 + x;
        let y1 = e.y1 as i64 + y;
        let x2 = e.x2 as i64 + x;
        let y2 = e.y2 as i64 + y;
        self.extents = PixmanBox32::new(x1 as i32, y1 as i32, x2 as i32, y2 as i32);

        if ((x1 - REGION_MIN) | (y1 - REGION_MIN) | (REGION_MAX - x2) | (REGION_MAX - y2)) >= 0 {
            if let RegionData::Rects(rects) = &mut self.data {
                for b in rects.iter_mut() {
                    b.x1 = (b.x1 as i64 + x) as i32;
                    b.y1 = (b.y1 as i64 + y) as i32;
                    b.x2 = (b.x2 as i64 + x) as i32;
                    b.y2 = (b.y2 as i64 + y) as i32;
                }
            }
            return;
        }

        if ((x2 - REGION_MIN) | (y2 - REGION_MIN) | (REGION_MAX - x1) | (REGION_MAX - y1)) <= 0 {
            self.extents.x2 = self.extents.x1;
            self.extents.y2 = self.extents.y1;
            self.data = RegionData::Rects(Vec::new());
            return;
        }

        if x1 < REGION_MIN {
            self.extents.x1 = REGION_MIN as i32;
        } else if x2 > REGION_MAX {
            self.extents.x2 = REGION_MAX as i32;
        }

        if y1 < REGION_MIN {
            self.extents.y1 = REGION_MIN as i32;
        } else if y2 > REGION_MAX {
            self.extents.y2 = REGION_MAX as i32;
        }

        let RegionData::Rects(rects) = &mut self.data else {
            return;
        };
        if rects.is_empty() {
            return;
        }

        let before = rects.len();
        let mut out: Vec<PixmanBox32> = Vec::with_capacity(before);
        for b in rects.iter() {
            let x1 = b.x1 as i64 + x;
            let y1 = b.y1 as i64 + y;
            let x2 = b.x2 as i64 + x;
            let y2 = b.y2 as i64 + y;

            if ((x2 - REGION_MIN) | (y2 - REGION_MIN) | (REGION_MAX - x1) | (REGION_MAX - y1)) <= 0
            {
                continue;
            }

            let mut nb = PixmanBox32::new(x1 as i32, y1 as i32, x2 as i32, y2 as i32);
            if x1 < REGION_MIN {
                nb.x1 = REGION_MIN as i32;
            } else if x2 > REGION_MAX {
                nb.x2 = REGION_MAX as i32;
            }

            if y1 < REGION_MIN {
                nb.y1 = REGION_MIN as i32;
            } else if y2 > REGION_MAX {
                nb.y2 = REGION_MAX as i32;
            }
            out.push(nb);
        }

        let removed = out.len() != before;
        *rects = out;
        if removed {
            if rects.len() == 1 {
                self.extents = rects[0];
                self.data = RegionData::Single;
            } else {
                self.set_extents();
            }
        }
    }

    /// `pixman_region32_contains_point`: the containing rectangle, if any
    /// (pixman's `box` out-parameter).
    pub fn contains_point(&self, x: i32, y: i32) -> Option<PixmanBox32> {
        let rects = self.rectangles();

        if rects.is_empty() || !in_box(&self.extents, x, y) {
            return None;
        }

        if rects.len() == 1 {
            return Some(self.extents);
        }

        // find_box_for_y: the first box whose y2 is below y
        let start = rects.partition_point(|b| b.y2 <= y);

        for b in &rects[start..] {
            if y < b.y1 || x < b.x1 {
                break; // missed it
            }

            if x >= b.x2 {
                continue; // not there yet
            }

            return Some(*b);
        }
        None
    }
}
