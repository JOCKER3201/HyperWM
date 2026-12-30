// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The tests after `math_region` are HyperWM additions: they check the native
// pixman region against hand-computed pixman results and against a bitmap
// reference that builds pixman's canonical y-x banded form row by row.

use hyperwm_utils::math::{CBox, PixmanBox32, PixmanRegion32, Region, Transform, Vector2D};

#[test]
fn math_region() {
    let mut rg = Region::from_box(&CBox::from_pos_size(
        Vector2D::new(20.0, 20.0),
        Vector2D::new(40.0, 40.0),
    ));

    let mut extents = rg.get_extents();
    assert_eq!(extents.pos(), Vector2D::new(20.0, 20.0));
    assert_eq!(extents.size(), Vector2D::new(40.0, 40.0));

    rg.scale(2.0);
    extents = rg.get_extents();
    assert_eq!(extents.pos(), Vector2D::new(40.0, 40.0));
    assert_eq!(extents.size(), Vector2D::new(80.0, 80.0));
}

fn b(x1: i32, y1: i32, x2: i32, y2: i32) -> PixmanBox32 {
    PixmanBox32::new(x1, y1, x2, y2)
}

#[test]
fn region_union_bands() {
    let mut r = Region::from_rect(0.0, 0.0, 10.0, 10.0);
    r.add_rect(5.0, 5.0, 10.0, 10.0);
    assert_eq!(
        r.get_rects(),
        vec![b(0, 0, 10, 5), b(0, 5, 15, 10), b(5, 10, 15, 15)]
    );
    assert_eq!(r.get_extents(), CBox::new(0.0, 0.0, 15.0, 15.0));

    // touching rectangles in a band merge, identical adjacent bands coalesce
    let mut t = Region::from_rect(0.0, 0.0, 10.0, 10.0);
    t.add_rect(10.0, 0.0, 10.0, 10.0);
    assert_eq!(t.get_rects(), vec![b(0, 0, 20, 10)]);
    t.add_rect(0.0, 10.0, 20.0, 5.0);
    assert_eq!(t.get_rects(), vec![b(0, 0, 20, 15)]);

    // two separate rectangles in one band, ordered by x
    let mut s = Region::from_rect(20.0, 0.0, 5.0, 5.0);
    s.add_rect(0.0, 0.0, 5.0, 5.0);
    assert_eq!(s.get_rects(), vec![b(0, 0, 5, 5), b(20, 0, 25, 5)]);
}

#[test]
fn region_subtract_hole() {
    let mut r = Region::from_rect(0.0, 0.0, 30.0, 30.0);
    r.subtract(&Region::from_rect(10.0, 10.0, 10.0, 10.0));
    assert_eq!(
        r.get_rects(),
        vec![
            b(0, 0, 30, 10),
            b(0, 10, 10, 20),
            b(20, 10, 30, 20),
            b(0, 20, 30, 30)
        ]
    );
    assert_eq!(r.get_extents(), CBox::new(0.0, 0.0, 30.0, 30.0));
    assert!(r.contains_point(&Vector2D::new(5.0, 15.0)));
    assert!(!r.contains_point(&Vector2D::new(15.0, 15.0)));
    assert!(r.contains_point(&Vector2D::new(29.0, 29.0)));
    assert!(!r.contains_point(&Vector2D::new(30.0, 29.0)));
    // the coordinates truncate towards zero
    assert!(r.contains_point(&Vector2D::new(-0.5, 0.0)));

    // subtracting everything leaves an empty region with degenerate extents
    let mut e = Region::from_rect(5.0, 6.0, 10.0, 10.0);
    e.add_rect(30.0, 30.0, 1.0, 1.0);
    e.subtract(&Region::from_rect(0.0, 0.0, 100.0, 100.0));
    assert!(e.empty());
    assert_eq!(e.get_extents(), CBox::new(5.0, 6.0, 0.0, 0.0));
}

#[test]
fn region_intersect_cases() {
    // single x single
    let mut r = Region::from_rect(0.0, 0.0, 10.0, 10.0);
    r.intersect_rect(5.0, 5.0, 10.0, 10.0);
    assert_eq!(r.get_rects(), vec![b(5, 5, 10, 10)]);

    // trivial reject keeps x1/y1 of the destination's extents
    let mut n = Region::from_rect(3.0, 4.0, 10.0, 10.0);
    n.intersect_rect(50.0, 50.0, 1.0, 1.0);
    assert!(n.empty());
    assert_eq!(n.get_extents(), CBox::new(3.0, 4.0, 0.0, 0.0));

    // general
    let mut g = Region::from_rect(0.0, 0.0, 30.0, 30.0);
    g.subtract(&Region::from_rect(10.0, 10.0, 10.0, 10.0));
    g.intersect_rect(5.0, 5.0, 20.0, 20.0);
    assert_eq!(
        g.get_rects(),
        vec![
            b(5, 5, 25, 10),
            b(5, 10, 10, 20),
            b(20, 10, 25, 20),
            b(5, 20, 25, 25)
        ]
    );
    assert_eq!(g.get_extents(), CBox::new(5.0, 5.0, 20.0, 20.0));
}

#[test]
fn region_invalid_rects() {
    // negative width: the rectangle is invalid and the region stays empty
    let r = Region::from_rect(10.0, 10.0, -5.0, 5.0);
    assert!(r.empty());
    let mut a = Region::from_rect(0.0, 0.0, 5.0, 5.0);
    a.add_rect(10.0, 10.0, -5.0, 5.0);
    assert_eq!(a.get_rects(), vec![b(0, 0, 5, 5)]);
    // zero-sized
    assert!(Region::from_rect(0.0, 0.0, 0.0, 10.0).empty());
}

#[test]
fn region_invert() {
    let mut r = Region::from_rect(10.0, 10.0, 10.0, 10.0);
    r.invert(&CBox::new(0.0, 0.0, 30.0, 30.0));
    assert_eq!(
        r.get_rects(),
        vec![
            b(0, 0, 30, 10),
            b(0, 10, 10, 20),
            b(20, 10, 30, 20),
            b(0, 20, 30, 30)
        ]
    );

    // an empty region inverts to the box itself
    let mut e = Region::new();
    e.invert(&CBox::new(1.0, 2.0, 3.0, 4.0));
    assert_eq!(e.get_rects(), vec![b(1, 2, 4, 6)]);

    // a disjoint box too, even a degenerate one (pixman stores it as is)
    let mut d = Region::from_rect(0.0, 0.0, 5.0, 5.0);
    d.invert(&CBox::new(10.0, 10.0, 0.0, 0.0));
    assert!(!d.empty());
    assert_eq!(d.get_rects(), vec![b(10, 10, 10, 10)]);
}

#[test]
fn region_translate_and_clip() {
    let mut r = Region::from_rect(0.0, 0.0, 10.0, 10.0);
    r.add_rect(20.0, 20.0, 10.0, 10.0);
    r.translate(&Vector2D::new(5.0, -5.0));
    assert_eq!(r.get_rects(), vec![b(5, -5, 15, 5), b(25, 15, 35, 25)]);
    assert_eq!(r.get_extents(), CBox::new(5.0, -5.0, 30.0, 30.0));

    // moving past i32::MAX clips; moving entirely out empties
    let mut c = Region::from_rect(0.0, 0.0, 10.0, 10.0);
    c.pixman_mut().translate(i32::MAX - 5, 0);
    assert_eq!(c.get_rects(), vec![b(i32::MAX - 5, 0, i32::MAX, 10)]);
    let mut o = Region::from_rect(10.0, 10.0, 10.0, 10.0);
    o.pixman_mut().translate(i32::MAX - 5, 0);
    assert!(o.empty());

    // clipping a multi-rectangle region drops the rectangles that leave
    let mut m = Region::from_rect(0.0, 0.0, 10.0, 10.0);
    m.add_rect(100.0, 20.0, 10.0, 10.0);
    m.pixman_mut().translate(i32::MAX - 50, 0);
    assert_eq!(m.get_rects(), vec![b(i32::MAX - 50, 0, i32::MAX - 40, 10)]);
    assert_eq!(m.pixman().extents(), b(i32::MAX - 50, 0, i32::MAX - 40, 10));
}

#[test]
fn region_scale_expand_transform() {
    let mut s = Region::from_rect(1.0, 1.0, 1.0, 1.0);
    s.scale(1.5);
    assert_eq!(s.get_rects(), vec![b(1, 1, 3, 3)]);

    // scaled rectangles that overlap are merged into canonical form
    let mut m = Region::from_rect(0.0, 0.0, 1.0, 1.0);
    m.add_rect(1.0, 0.0, 1.0, 1.0);
    m.add_rect(0.0, 2.0, 1.0, 1.0);
    m.scale_vec(&Vector2D::new(1.5, 1.0));
    assert_eq!(m.get_rects(), vec![b(0, 0, 3, 1), b(0, 2, 2, 3)]);

    let mut e = Region::from_rect(10.0, 10.0, 10.0, 10.0);
    e.add_rect(30.0, 10.0, 10.0, 10.0);
    e.expand(5.0);
    assert_eq!(e.get_rects(), vec![b(5, 5, 45, 25)]);

    let mut t = Region::from_rect(10.0, 20.0, 30.0, 40.0);
    t.transform(Transform::_90, 100.0, 200.0);
    assert_eq!(t.get_rects(), vec![b(140, 10, 180, 40)]);

    let mut ra = Region::from_rect(-20000000.0, 0.0, 40000000.0, 10.0);
    ra.rationalize();
    assert_eq!(ra.get_rects(), vec![b(-10000000, 0, 10000000, 10)]);
}

#[test]
fn region_closest_point() {
    let mut r = Region::from_rect(0.0, 0.0, 10.0, 10.0);
    r.add_rect(20.0, 0.0, 10.0, 10.0);
    assert_eq!(
        r.closest_point(&Vector2D::new(5.0, 5.0)),
        Vector2D::new(5.0, 5.0)
    );
    // the distance is measured from the origin, not from the point
    assert_eq!(
        r.closest_point(&Vector2D::new(15.0, 20.0)),
        Vector2D::new(9.0, 9.0)
    );
    assert_eq!(
        r.closest_point(&Vector2D::new(40.0, 5.0)),
        Vector2D::new(9.0, 5.0)
    );
}

#[test]
fn region_for_each_rect_order() {
    let mut r = Region::new();
    r.add_rect(50.0, 50.0, 5.0, 5.0);
    r.add_rect(0.0, 50.0, 5.0, 5.0);
    r.add_rect(25.0, 0.0, 5.0, 5.0);
    let mut seen = Vec::new();
    r.for_each_rect(|b| seen.push(*b));
    assert_eq!(
        seen,
        vec![b(25, 0, 30, 5), b(0, 50, 5, 55), b(50, 50, 55, 55)]
    );
    assert_eq!(seen, r.get_rects());
}

#[test]
fn region_init_rects_validates() {
    let p = PixmanRegion32::new_rects(&[
        b(0, 0, 10, 10),
        b(5, 5, 15, 15),
        b(3, 3, 3, 9),
        b(20, 20, 10, 30),
    ]);
    assert_eq!(
        p.rectangles(),
        &[b(0, 0, 10, 5), b(0, 5, 15, 10), b(5, 10, 15, 15)]
    );
    assert_eq!(p.extents(), b(0, 0, 15, 15));
    assert!(!PixmanRegion32::new_rects(&[b(0, 0, 0, 0), b(1, 1, 1, 5)]).not_empty());
    assert_eq!(
        PixmanRegion32::new_rects(&[b(0, 0, 0, 0), b(1, 1, 2, 5)]).rectangles(),
        &[b(1, 1, 2, 5)]
    );
}

// ---------------------------------------------------------------------------
// Bitmap reference
// ---------------------------------------------------------------------------

const LO: i32 = -8;
const HI: i32 = 56;
const N: usize = (HI - LO) as usize;

type Bitmap = Vec<[bool; N]>;

fn empty_bitmap() -> Bitmap {
    vec![[false; N]; N]
}

fn fill(bm: &mut Bitmap, r: &PixmanBox32, on: bool) {
    for y in r.y1.max(LO)..r.y2.min(HI) {
        for x in r.x1.max(LO)..r.x2.min(HI) {
            bm[(y - LO) as usize][(x - LO) as usize] = on;
        }
    }
}

fn bitmap_of(region: &Region) -> Bitmap {
    let mut bm = empty_bitmap();
    for r in region.get_rects() {
        fill(&mut bm, &r, true);
    }
    bm
}

/// pixman's canonical form: rows with identical maximal spans grouped into
/// bands, bands top to bottom, spans left to right.
fn canonical(bm: &Bitmap) -> Vec<PixmanBox32> {
    let spans = |row: &[bool; N]| {
        let mut out = Vec::new();
        let mut x = 0;
        while x < N {
            if row[x] {
                let start = x;
                while x < N && row[x] {
                    x += 1;
                }
                out.push((start as i32 + LO, x as i32 + LO));
            } else {
                x += 1;
            }
        }
        out
    };
    let mut rects = Vec::new();
    let mut y = 0;
    while y < N {
        let s = spans(&bm[y]);
        let start = y;
        while y < N && spans(&bm[y]) == s {
            y += 1;
        }
        for (x1, x2) in s {
            rects.push(PixmanBox32::new(x1, start as i32 + LO, x2, y as i32 + LO));
        }
    }
    rects
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    fn range(&mut self, lo: i32, hi: i32) -> i32 {
        lo + (self.next() % (hi - lo) as u32) as i32
    }
    fn rect(&mut self) -> PixmanBox32 {
        let x = self.range(0, 36);
        let y = self.range(0, 36);
        PixmanBox32::new(x, y, x + self.range(1, 10), y + self.range(1, 10))
    }
}

fn region_of(rects: &[PixmanBox32]) -> (Region, Bitmap) {
    let mut r = Region::new();
    let mut bm = empty_bitmap();
    for b in rects {
        r.add_rect(
            b.x1 as f64,
            b.y1 as f64,
            (b.x2 - b.x1) as f64,
            (b.y2 - b.y1) as f64,
        );
        fill(&mut bm, b, true);
    }
    (r, bm)
}

fn check(region: &Region, bm: &Bitmap, what: &str) {
    let expected = canonical(bm);
    assert_eq!(region.get_rects(), expected, "{what}");
    assert_eq!(region.empty(), expected.is_empty(), "{what}");
    if !expected.is_empty() {
        let e = region.pixman().extents();
        let bx1 = expected.iter().map(|r| r.x1).min().unwrap();
        let bx2 = expected.iter().map(|r| r.x2).max().unwrap();
        assert_eq!(
            e,
            PixmanBox32::new(bx1, expected[0].y1, bx2, expected.last().unwrap().y2),
            "{what} extents"
        );
    }
    for y in LO..HI {
        for x in LO..HI {
            let inside = bm[(y - LO) as usize][(x - LO) as usize];
            assert_eq!(
                region.pixman().contains_point(x, y).is_some(),
                inside,
                "{what} point {x},{y}"
            );
        }
    }
}

#[test]
fn region_random_against_bitmap() {
    let mut rng = Lcg(0x5eed);
    for round in 0..300 {
        let na = rng.range(1, 7) as usize;
        let nb = rng.range(1, 7) as usize;
        let ra: Vec<_> = (0..na).map(|_| rng.rect()).collect();
        let rb: Vec<_> = (0..nb).map(|_| rng.rect()).collect();
        let (a, abm) = region_of(&ra);
        let (bb, bbm) = region_of(&rb);
        check(&a, &abm, &format!("round {round}: build"));

        let mut u = a.copy();
        u.add(&bb);
        let mut ubm = abm.clone();
        for b in &rb {
            fill(&mut ubm, b, true);
        }
        check(&u, &ubm, &format!("round {round}: union"));

        let mut s = a.copy();
        s.subtract(&bb);
        let mut sbm = abm.clone();
        for b in &rb {
            fill(&mut sbm, b, false);
        }
        check(&s, &sbm, &format!("round {round}: subtract"));

        let mut i = a.copy();
        i.intersect(&bb);
        let mut ibm = empty_bitmap();
        for y in 0..N {
            for x in 0..N {
                ibm[y][x] = abm[y][x] && bbm[y][x];
            }
        }
        check(&i, &ibm, &format!("round {round}: intersect"));

        let inv_box = rng.rect();
        let mut v = a.copy();
        v.invert_pixman(&inv_box);
        let mut vbm = empty_bitmap();
        fill(&mut vbm, &inv_box, true);
        for y in 0..N {
            for x in 0..N {
                vbm[y][x] = vbm[y][x] && !abm[y][x];
            }
        }
        if a.empty() || !overlaps(&inv_box, &a.pixman().extents()) {
            assert_eq!(v.get_rects(), vec![inv_box]);
        } else {
            check(&v, &vbm, &format!("round {round}: invert"));
        }

        let (dx, dy) = (rng.range(-6, 7), rng.range(-6, 7));
        let mut t = a.copy();
        t.translate(&Vector2D::new(dx as f64, dy as f64));
        let mut tbm = empty_bitmap();
        for b in &ra {
            fill(
                &mut tbm,
                &PixmanBox32::new(b.x1 + dx, b.y1 + dy, b.x2 + dx, b.y2 + dy),
                true,
            );
        }
        check(&t, &tbm, &format!("round {round}: translate"));

        let rebuilt = Region::from_pixman(&PixmanRegion32::new_rects(&a.get_rects()));
        assert_eq!(
            rebuilt.get_rects(),
            a.get_rects(),
            "round {round}: init_rects"
        );
        assert_eq!(bitmap_of(&rebuilt), abm);
    }
}

fn overlaps(r1: &PixmanBox32, r2: &PixmanBox32) -> bool {
    r1.x2 > r2.x1 && r1.x1 < r2.x2 && r1.y2 > r2.y1 && r1.y1 < r2.y2
}
