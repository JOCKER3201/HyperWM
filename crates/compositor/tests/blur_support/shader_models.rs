// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test support (fleet Picture and tools, unit blur): models of the blur effect
// shaders (shaders/glsl: blurFinish.glsl, glassFinish.glsl, frostfinish.frag,
// heatshimmerfinish.frag, prismfinish.frag, dropsfinish.frag, aurorafinish.frag, acrylicfinish.frag,
// waterfinish.frag, waterstep.frag, fluidJar.glsl, fluidjarinit.frag and fluidjarstep.frag; cm/cm_helpers.glsl's
// transfer functions), written from those sources in single
// precision, operation by operation, so that blur_pixels.rs compares what lavapipe draws with values computed here.
//
// - Positions: a fragment's `gl_FragCoord` is its pixel's centre (x + 0.5, y + 0.5) with memory row 0 at y = 0, as
//   in the renderer, whose framebuffers start at the displayed top; `v_texcoord` is gl_FragCoord over the
//   target's size, so `dFdx(v_texcoord)` is (1 / width, 0) and `dFdy(v_texcoord)` is (0, 1 / height). A displaced
//   texture coordinate is expressed in pixels: `v_texcoord + d * dFdx(v_texcoord)` samples at x + 0.5 + d.
// - Backdrops: the cases blur a uniform colour (every sample is that colour, whatever the displacement) or a grey
//   ramp along x whose column i holds i / 255; linear filtering of a linear function is that function, and the dual
//   Kawase passes keep it away from the texture's edges, so a sample at pixel position xs reads (xs - 0.5) / 255.
// - Derivatives: a GPU forms dFdx and dFdy from the 2 x 2 quad of fragments (quads start at even coordinates); fine
//   derivatives difference within the fragment's own row or column, coarse ones within the quad's first. The models
//   compute both, and a pixel matches when it matches either.
// - Discontinuities: a comparison, a step, a floor or a hash whose argument lies within rounding distance of its
//   threshold may resolve either way on the GPU (fused multiply-adds, other rounding). Every such site records how
//   far its argument lies from the threshold (`guard`); a pixel whose evaluation came closer than `GUARD_EPSILON`
//   is not compared. The hashes' last stage multiplies values near 100 and 50, so their values carry an error of
//   about 2e-3 (`HASH_ERROR`): their last `fract` skips arguments near an integer, and a pixel whose model moves by
//   more than one step when every hash value moves by ±`HASH_ERROR` (`set_hash_offset`) is not compared either (a
//   drop of a fraction of a pixel, placed by hashes, is that sensitive).

#![allow(dead_code)]

use std::cell::Cell;
use std::ops::{Add, Div, Mul, Neg, Sub};

use hyperwm_compositor::helpers::cm::color_management::TransferFunction;

// ---------------------------------------------------------------------------
// GLSL in single precision
// ---------------------------------------------------------------------------

/// A `vec2`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct V2 {
    pub x: f32,
    pub y: f32,
}

pub const fn v2(x: f32, y: f32) -> V2 {
    V2 { x, y }
}

impl Add for V2 {
    type Output = V2;
    fn add(self, o: V2) -> V2 {
        v2(self.x + o.x, self.y + o.y)
    }
}

impl Sub for V2 {
    type Output = V2;
    fn sub(self, o: V2) -> V2 {
        v2(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f32> for V2 {
    type Output = V2;
    fn mul(self, s: f32) -> V2 {
        v2(self.x * s, self.y * s)
    }
}

impl Mul<V2> for V2 {
    type Output = V2;
    fn mul(self, o: V2) -> V2 {
        v2(self.x * o.x, self.y * o.y)
    }
}

impl Div<f32> for V2 {
    type Output = V2;
    fn div(self, s: f32) -> V2 {
        v2(self.x / s, self.y / s)
    }
}

impl Div<V2> for V2 {
    type Output = V2;
    fn div(self, o: V2) -> V2 {
        v2(self.x / o.x, self.y / o.y)
    }
}

impl Neg for V2 {
    type Output = V2;
    fn neg(self) -> V2 {
        v2(-self.x, -self.y)
    }
}

impl V2 {
    pub fn dot(self, o: V2) -> f32 {
        self.x * o.x + self.y * o.y
    }

    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub fn abs(self) -> V2 {
        v2(self.x.abs(), self.y.abs())
    }

    pub fn max(self, o: V2) -> V2 {
        v2(self.x.max(o.x), self.y.max(o.y))
    }

    pub fn min_component(self) -> f32 {
        self.x.min(self.y)
    }

    pub fn splat(s: f32) -> V2 {
        v2(s, s)
    }
}

pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a * (1.0 - t) + b * t
}

pub fn mix2(a: V2, b: V2, t: V2) -> V2 {
    v2(mix(a.x, b.x, t.x), mix(a.y, b.y, t.y))
}

pub fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}

pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// GLSL's `sign`.
pub fn sign(x: f32) -> f32 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize3(a: [f32; 3]) -> [f32; 3] {
    let l = dot3(a, a).sqrt();
    [a[0] / l, a[1] / l, a[2] / l]
}

// ---------------------------------------------------------------------------
// Discontinuities
// ---------------------------------------------------------------------------

/// A pixel whose evaluation came this close to a threshold is not compared.
pub const GUARD_EPSILON: f32 = 1e-3;

thread_local! {
    static MARGIN: Cell<f32> = const { Cell::new(f32::INFINITY) };
}

/// Records that a discontinuity's argument lies `distance` from its threshold.
pub fn guard(distance: f32) {
    MARGIN.with(|m| m.set(m.get().min(distance.abs())));
}

/// Starts an evaluation.
pub fn reset_guard() {
    MARGIN.with(|m| m.set(f32::INFINITY));
}

/// Whether the evaluation since `reset_guard` stayed clear of every threshold.
pub fn guarded() -> bool {
    MARGIN.with(|m| m.get()) >= GUARD_EPSILON
}

/// The hashes' last `fract` skips arguments within 0.002 of an integer.
pub const HASH_GUARD_SCALE: f32 = 0.5;
/// Frost's cell comparisons skip distances within 0.002 of each other.
pub const CELL_GUARD_SCALE: f32 = 0.5;

/// The error a hash value may carry on the GPU.
pub const HASH_ERROR: f32 = 2e-3;

thread_local! {
    static HASH_OFFSET: Cell<f32> = const { Cell::new(0.0) };
}

/// Adds `offset` to every hash value until it is set back to 0: a model
/// evaluated with ±`HASH_ERROR` shows how much the pixel depends on the
/// hashes' rounding (a drop of a fraction of a pixel moves with it).
pub fn set_hash_offset(offset: f32) {
    HASH_OFFSET.with(|o| o.set(offset));
}

/// `floor` whose result changes at integers.
pub fn floor_g(x: f32) -> f32 {
    guard(x - x.round());
    x.floor()
}

/// `fract` whose result jumps at integers.
pub fn fract_g(x: f32) -> f32 {
    guard(x - x.round());
    fract(x)
}

/// `step(edge, x)` (0 below the edge, 1 from it on).
pub fn step_g(edge: f32, x: f32) -> f32 {
    guard(x - edge);
    if x < edge { 0.0 } else { 1.0 }
}

/// `step(edge, x)` of a hash value (its argument carries the hash's error).
pub fn step_hash(edge: f32, x: f32) -> f32 {
    guard((x - edge) * 0.1);
    if x < edge { 0.0 } else { 1.0 }
}

/// blurFinish.glsl's `hash(p)`.
pub fn hash(p: V2) -> f32 {
    let k = 1689.1984f32;
    let mut p3 = [fract(p.x * k), fract(p.y * k), fract(p.x * k)];
    let d = p3[0] * (p3[1] + 33.33) + p3[1] * (p3[2] + 33.33) + p3[2] * (p3[0] + 33.33);
    for c in &mut p3 {
        *c += d;
    }
    let arg = (p3[0] + p3[1]) * p3[2];
    guard((arg - arg.round()) * HASH_GUARD_SCALE);
    fract(arg) + HASH_OFFSET.with(|o| o.get())
}

/// fluidJar.glsl's `fluid_jar_hash13(value)`.
pub fn fluid_jar_hash13(value: [f32; 3]) -> f32 {
    let mut v = value.map(|c| fract(c * 0.1031));
    let d = v[0] * (v[1] + 33.33) + v[1] * (v[2] + 33.33) + v[2] * (v[0] + 33.33);
    for c in &mut v {
        *c += d;
    }
    fract((v[0] + v[1]) * v[2])
}

// ---------------------------------------------------------------------------
// Derivatives
// ---------------------------------------------------------------------------

/// How the GPU forms derivatives: per axis, fine (within the fragment's own
/// row or column) or coarse (within the quad's first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Derivatives {
    pub x_fine: bool,
    pub y_fine: bool,
}

pub const BOTH: [Derivatives; 4] = [
    Derivatives {
        x_fine: true,
        y_fine: true,
    },
    Derivatives {
        x_fine: false,
        y_fine: false,
    },
    Derivatives {
        x_fine: true,
        y_fine: false,
    },
    Derivatives {
        x_fine: false,
        y_fine: true,
    },
];

/// The fragment coordinate of pixel (`x`, `y`).
pub fn frag_coord(x: u32, y: u32) -> V2 {
    v2(x as f32 + 0.5, y as f32 + 0.5)
}

/// `dFdx` at pixel (`x`, `y`) of the value `f` gives at a fragment coordinate.
pub fn ddx(mode: Derivatives, x: u32, y: u32, f: &dyn Fn(V2) -> f32) -> f32 {
    let qx = (x & !1) as f32;
    let row = if mode.x_fine { y } else { y & !1 } as f32;
    f(v2(qx + 1.5, row + 0.5)) - f(v2(qx + 0.5, row + 0.5))
}

/// `dFdy` at pixel (`x`, `y`).
pub fn ddy(mode: Derivatives, x: u32, y: u32, f: &dyn Fn(V2) -> f32) -> f32 {
    let qy = (y & !1) as f32;
    let column = if mode.y_fine { x } else { x & !1 } as f32;
    f(v2(column + 0.5, qy + 1.5)) - f(v2(column + 0.5, qy + 0.5))
}

/// `fwidth` at pixel (`x`, `y`).
pub fn fwidth(mode: Derivatives, x: u32, y: u32, f: &dyn Fn(V2) -> f32) -> f32 {
    ddx(mode, x, y, f).abs() + ddy(mode, x, y, f).abs()
}

// ---------------------------------------------------------------------------
// Backdrops and transfer functions
// ---------------------------------------------------------------------------

/// What the finish samples (`tex`, and `sharpTex` where the effect reads it).
#[derive(Clone, Copy, Debug)]
pub enum Backdrop {
    /// Every texel holds this colour (already quantised to 8 bits).
    Uniform([f32; 3]),
    /// Column i holds grey i / 255.
    RampX,
}

impl Backdrop {
    /// The colour sampled at pixel position `xs` (a pixel's centre is x + 0.5).
    pub fn sample(&self, xs: f32) -> [f32; 3] {
        match self {
            Backdrop::Uniform(c) => *c,
            Backdrop::RampX => {
                let v = (xs - 0.5) / 255.0;
                [v, v, v]
            }
        }
    }
}

/// cm_helpers.glsl's `toLinearRGB` for the default image description's
/// transfer function (sRGB or gamma 2.2).
pub fn to_linear(c: f32, tf: TransferFunction) -> f32 {
    match tf {
        TransferFunction::Srgb => {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        _ => c.max(0.0).powf(2.2),
    }
}

/// cm_helpers.glsl's `fromLinearRGB`.
pub fn from_linear(c: f32, tf: TransferFunction) -> f32 {
    match tf {
        TransferFunction::Srgb => {
            if c <= 0.0031308 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }
        }
        _ => c.max(0.0).powf(1.0 / 2.2),
    }
}

/// The glass finishes' light direction.
pub const LIGHT_DIRECTION: V2 = v2(-0.451219, 0.892413);

/// `normal /= max(1.0, length(normal))`.
pub fn clamp_unit(n: V2) -> V2 {
    n / n.length().max(1.0)
}

/// glassFinish.glsl's `glassFinish(normal)` (blurFinish with noise 0 and
/// brightness 1 leaves the colour as it is) at pixel column `x`.
pub fn glass_finish(
    n: V2,
    x: u32,
    backdrop: &Backdrop,
    refraction: f32,
    roughness: f32,
) -> [f32; 3] {
    let n = clamp_unit(n);
    let c = backdrop.sample(x as f32 + 0.5 + refraction * n.x);
    let emboss = n.dot(LIGHT_DIRECTION);
    c.map(|v| v * (1.0 + emboss * roughness * 0.12))
}

/// The glass finishes' pattern position of a fragment.
pub fn glass_position(frag: V2, glass_position: V2, glass_size: f32) -> V2 {
    (frag - glass_position) / glass_size
}

// ---------------------------------------------------------------------------
// Frost
// ---------------------------------------------------------------------------

fn frost_random(cell: V2) -> V2 {
    v2(hash(cell + v2(13.37, 71.91)), hash(cell + v2(83.17, 29.53)))
}

fn frost_warp(p: V2) -> V2 {
    const D1: V2 = v2(1.73, -1.21);
    const D2: V2 = v2(1.11, 1.87);
    const D3: V2 = v2(-2.19, 0.83);
    let mut warp = v2((p.dot(D1) + 0.7).sin(), (p.dot(D2) + 1.9).cos());
    warp = warp + v2((p.dot(D3) + 2.8).cos(), (p.dot(D1 - D2) + 4.1).sin()) * 0.45;
    warp * 0.16
}

/// `frost_cellular`: the offsets to the nearest and the second nearest cell
/// centre. A swap of two nearly equal distances changes the result, so the
/// comparisons guard differences below 0.01.
fn frost_cellular(p: V2) -> (V2, V2) {
    let base = v2(floor_g(p.x), floor_g(p.y));
    let mut nearest_distance = 1e10f32;
    let mut second_distance = 1e10f32;
    let mut nearest = V2::default();
    let mut second = V2::default();
    for y in -1..=1 {
        for x in -1..=1 {
            let cell = base + v2(x as f32, y as f32);
            let center = cell + mix2(V2::splat(0.16), V2::splat(0.84), frost_random(cell));
            let offset = p - center;
            let distance = offset.dot(offset);
            if nearest_distance < 1e9 {
                guard((distance - nearest_distance) * CELL_GUARD_SCALE);
            }
            if second_distance < 1e9 {
                guard((distance - second_distance) * CELL_GUARD_SCALE);
            }
            if distance < nearest_distance {
                second_distance = nearest_distance;
                second = nearest;
                nearest_distance = distance;
                nearest = offset;
            } else if distance < second_distance {
                second_distance = distance;
                second = offset;
            }
        }
    }
    (nearest, second)
}

/// The frost pattern's warped position and cellular offsets at a fragment.
fn frost_surface(frag: V2, gp: V2, gs: f32) -> (V2, V2, V2) {
    let mut p = glass_position(frag, gp, gs);
    p = p + frost_warp(p);
    let (nearest, second) = frost_cellular(p);
    (p, nearest, second)
}

/// `length(secondOffset) - length(nearestOffset)` at a fragment.
pub fn frost_boundary(frag: V2, gp: V2, gs: f32) -> f32 {
    let (_, nearest, second) = frost_surface(frag, gp, gs);
    second.length() - nearest.length()
}

/// `frostGradient(position)` at pixel (`x`, `y`).
pub fn frost_normal(mode: Derivatives, x: u32, y: u32, gp: V2, gs: f32) -> V2 {
    let (p, nearest, second) = frost_surface(frag_coord(x, y), gp, gs);
    let boundary = second.length() - nearest.length();
    let seam_width = 0.028 + fwidth(mode, x, y, &|f| frost_boundary(f, gp, gs)) * 1.5;
    let seam = 1.0 - smoothstep(0.0, seam_width, boundary);
    let mut seam_direction = second - nearest;
    seam_direction = seam_direction / seam_direction.length().max(0.0001);
    let grain = v2(p.dot(v2(2.61, -1.43)).sin(), p.dot(v2(1.19, 2.37)).cos()) * 0.09;
    nearest * 0.34 + grain + seam_direction * seam * 0.55
}

// ---------------------------------------------------------------------------
// Heat shimmer
// ---------------------------------------------------------------------------

/// `heat_shimmer_normal(position)`.
pub fn heat_shimmer_normal(position: V2, time: f32) -> V2 {
    let mut warped = position;
    warped.x += (position.y * 0.73 - time).sin() * 0.32;
    warped.y += (position.x * 0.41 + time).sin() * 0.12;

    let broad = warped.y * 1.15 + warped.x * 0.22 + time;
    let detail = warped.y * 2.37 - warped.x * 0.31 + time * 2.0;
    let cross = warped.x * 0.74 + warped.y * 0.41 - time;

    v2(
        broad.cos() * 0.46 + detail.cos() * 0.22 + cross.sin() * 0.09,
        cross.cos() * 0.09 + detail.sin() * 0.05,
    )
}

// ---------------------------------------------------------------------------
// Prism
// ---------------------------------------------------------------------------

const TAU: f32 = 6.283_185_5;

fn triangle_wave(phase: f32) -> f32 {
    1.0 - (fract(phase) * 2.0 - 1.0).abs()
}

fn distance_to_fold(phase: f32) -> f32 {
    let phase = fract(phase);
    phase.min(1.0 - phase).min((phase - 0.5).abs())
}

fn prism_phase(position: V2) -> [f32; 3] {
    const AXIS_A: V2 = v2(1.0, 0.0);
    const AXIS_B: V2 = v2(-0.5, 0.866_025_4);
    const AXIS_C: V2 = v2(-0.5, -0.866_025_4);
    [
        position.dot(AXIS_A),
        position.dot(AXIS_B),
        position.dot(AXIS_C),
    ]
}

/// The fold distance of `prismSurface` at a fragment.
pub fn prism_fold_distance(frag: V2, gp: V2, gs: f32) -> f32 {
    let phase = prism_phase(glass_position(frag, gp, gs));
    distance_to_fold(phase[0]).min(distance_to_fold(phase[1]).min(distance_to_fold(phase[2])))
}

/// `prismSurface(position, edge, spectrumPhase)` at pixel (`x`, `y`):
/// (normal, edge, spectrum phase).
pub fn prism_surface(mode: Derivatives, x: u32, y: u32, gp: V2, gs: f32) -> (V2, f32, f32) {
    const AXIS_A: V2 = v2(1.0, 0.0);
    const AXIS_B: V2 = v2(-0.5, 0.866_025_4);
    const AXIS_C: V2 = v2(-0.5, -0.866_025_4);
    let frag = frag_coord(x, y);
    let phase = prism_phase(glass_position(frag, gp, gs));
    let slope = phase.map(|p| 1.0 - 2.0 * step_g(0.5, fract_g(p)));
    let mut normal = (AXIS_A * slope[0] + AXIS_B * slope[1] + AXIS_C * slope[2]) * 0.46;

    let cell = v2(floor_g(phase[0]), floor_g(phase[1]));
    let variation =
        v2(hash(cell + v2(19.17, 73.41)), hash(cell + v2(61.83, 11.29))) - V2::splat(0.5);
    normal = normal + variation * 0.18;

    let fold_distance = prism_fold_distance(frag, gp, gs);
    let antialias = fwidth(mode, x, y, &|f| prism_fold_distance(f, gp, gs)).max(0.001);
    let edge = 1.0 - smoothstep(antialias * 0.65, antialias * 2.8, fold_distance);

    let height = triangle_wave(phase[0]) + triangle_wave(phase[1]) + triangle_wave(phase[2]);
    let spectrum_phase = fract(height * 0.19 + hash(cell) * 0.24);
    (normal, edge, spectrum_phase)
}

/// `prismFinish(normal, edge, spectrumPhase)` at pixel column `x` (`tex`
/// and `sharpTex` both read `backdrop`).
pub fn prism_finish(
    n: V2,
    edge: f32,
    spectrum_phase: f32,
    x: u32,
    backdrop: &Backdrop,
    refraction: f32,
    roughness: f32,
) -> [f32; 3] {
    let n = clamp_unit(n);
    let shift = refraction * n.x;
    let centre = x as f32 + 0.5 + shift * 0.72;
    let dispersion = mix(0.12, 0.28, roughness);
    let red = centre + shift * dispersion;
    let blue = centre - shift * dispersion;

    let blurred = backdrop.sample(centre);
    let sharp_center = backdrop.sample(centre);
    let dispersed = [
        backdrop.sample(red)[0],
        sharp_center[1],
        backdrop.sample(blue)[2],
    ];
    let clarity = smoothstep(0.0, 6.0, refraction) * mix(0.24, 0.42, roughness);
    let mut c = mix3(blurred, dispersed, clarity);

    let emboss = n.dot(LIGHT_DIRECTION);
    let highlight = edge * roughness * (0.018 + 0.055 * emboss.max(0.0));
    let offsets = [0.0f32, 0.333333, 0.666667];
    for (i, v) in c.iter_mut().enumerate() {
        let spectrum = 0.58 + 0.42 * (TAU * (spectrum_phase + offsets[i])).cos();
        *v *= 1.0 + emboss * roughness * 0.1;
        *v += spectrum * highlight;
    }
    c
}

// ---------------------------------------------------------------------------
// Drops
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
pub struct DropSurface {
    pub height: f32,
    pub clarity: f32,
}

fn combine(first: DropSurface, second: DropSurface) -> DropSurface {
    DropSurface {
        height: first.height.max(second.height),
        clarity: first.clarity.max(second.clarity),
    }
}

/// `hash(t0 + t1 + ...)` where `t0` varies and the rest are constants. A
/// shader compiler may fold the constants first (`t0 + (t1 + ...)`), which
/// rounds differently, and a key one unit in the last place apart hashes to
/// an unrelated value: where the two orders disagree the pixel is skipped.
fn hash_sum(terms: &[V2]) -> f32 {
    let mut left = terms[0];
    for t in &terms[1..] {
        left = left + *t;
    }
    let value = hash(left);
    if terms.len() > 2 {
        let mut constants = terms[1];
        for t in &terms[2..] {
            constants = constants + *t;
        }
        if (hash(terms[0] + constants) - value).abs() > HASH_ERROR {
            guard(0.0);
        }
    }
    value
}

/// `drop_random(cell + offset, seed)`.
fn drop_random(cell: V2, offset: V2, seed: f32) -> [f32; 4] {
    // dropsfinish.frag's literal (not the golden ratio's f32 value).
    #[allow(clippy::approx_constant)]
    let s = v2(seed, seed * 1.61803);
    [
        hash_sum(&[cell, offset, s, v2(17.17, 91.73)]),
        hash_sum(&[cell, offset, s, v2(63.31, 11.89)]),
        hash_sum(&[cell, offset, s, v2(37.61, 53.47)]),
        hash_sum(&[cell, offset, s, v2(79.13, 41.27)]),
    ]
}

fn spherical_cap(offset: V2) -> f32 {
    let distance_squared = offset.dot(offset);
    let edge = 1.0 - smoothstep(0.82, 1.0, distance_squared);
    (1.0 - distance_squared).max(0.0).sqrt() * edge
}

fn pulse(begin: f32, peak: f32, fade: f32, end: f32, value: f32) -> f32 {
    smoothstep(begin, peak, value) * (1.0 - smoothstep(fade, end, value))
}

fn smoother_step(begin: f32, end: f32, value: f32) -> f32 {
    let progress = ((value - begin) / (end - begin).max(0.001)).clamp(0.0, 1.0);
    progress * progress * progress * (progress * (progress * 6.0 - 15.0) + 10.0)
}

fn smoother_step_velocity(begin: f32, end: f32, value: f32) -> f32 {
    let progress = ((value - begin) / (end - begin).max(0.001)).clamp(0.0, 1.0);
    let inverse = 1.0 - progress;
    30.0 * progress * progress * inverse * inverse / (end - begin).max(0.001)
}

fn trail_center(offset: f32, center: f32, r: [f32; 3]) -> f32 {
    let result = center + (offset * mix(7.0, 12.0, r[2])).sin() * mix(0.018, 0.055, r[0]);
    result + (offset * 23.0).sin() * 0.009 * r[1]
}

const DROP_CELL_SIZE: V2 = v2(1.45, 3.2);

fn static_rain_layer(position: V2, seed: f32, density: f32) -> DropSurface {
    let column = floor_g(position.x / DROP_CELL_SIZE.x);
    let column_shift = hash(v2(column, seed + 9.71));
    let grid_position = position / DROP_CELL_SIZE + v2(0.0, column_shift);
    let cell = v2(floor_g(grid_position.x), floor_g(grid_position.y));
    let local = v2(fract(grid_position.x), fract(grid_position.y));
    let r = drop_random(cell, V2::default(), seed);

    let presence = step_hash(1.0 - density, r[3]);
    if presence <= 0.0 {
        return DropSurface::default();
    }
    let center = v2(mix(0.22, 0.78, r[0]), mix(0.18, 0.38, r[1]));
    let radius = v2(mix(0.11, 0.17, r[2]), mix(0.075, 0.12, r[0]));

    let body_offset = local - center;
    let vertical_position = body_offset.y / radius.y;
    let taper = mix(1.05, 0.58, smoothstep(-0.75, 0.95, vertical_position));
    let body = spherical_cap(v2(body_offset.x / (radius.x * taper), vertical_position));

    let trail_start = center.y + radius.y * 0.55;
    let trail_length = mix(0.3, 0.52, r[1]).min(0.96 - trail_start);
    let trail_progress = (local.y - trail_start) / trail_length.max(0.001);
    let trail_window =
        smoothstep(0.0, 0.08, trail_progress) * (1.0 - smoothstep(0.82, 1.0, trail_progress));

    let trail_offset = (local.y - trail_start).max(0.0);
    let trail_x = trail_center(trail_offset, center.x, [r[0], r[1], r[2]]);

    let trail_width = mix(
        radius.x * 0.3,
        radius.x * 0.12,
        trail_progress.clamp(0.0, 1.0),
    );
    let trail_distance = (local.x - trail_x).abs() / trail_width.max(0.001);
    let trail_profile = (1.0 - trail_distance * trail_distance).max(0.0).sqrt();
    let breakup = mix(
        0.45,
        1.0,
        smoothstep(-0.3, 0.25, ((local.y + r[2]) * 43.0).sin()),
    );
    let trail = trail_profile * trail_window * breakup * 0.24;

    let satellite_progress = mix(0.28, 0.7, r[2]);
    let satellite_y = trail_start + trail_length * satellite_progress;
    let satellite_offset = satellite_y - trail_start;
    let satellite_x = trail_center(satellite_offset, center.x, [r[0], r[1], r[2]]);
    let satellite_radius = radius * mix(0.18, 0.3, r[1]);
    let satellite = spherical_cap((local - v2(satellite_x, satellite_y)) / satellite_radius) * 0.55;

    let height = body.max(trail.max(satellite));
    let clarity = (smoothstep(0.04, 0.34, body) * 0.72)
        .max((smoothstep(0.015, 0.2, trail) * 0.36).max(smoothstep(0.04, 0.35, satellite) * 0.5));
    DropSurface { height, clarity }
}

fn stick_slip_progress(phase: f32, r: [f32; 4]) -> f32 {
    let shift = (r[2] - 0.5) * 0.05;
    let mut progress = 0.0;
    progress += smoother_step(0.13 + shift, 0.28 + shift, phase) * 0.16;
    progress += smoother_step(0.41 - shift, 0.58 - shift, phase) * 0.29;
    progress += smoother_step(0.68 + shift, 0.91 + shift, phase) * 0.55;
    progress
}

fn slide_amount(phase: f32, r: [f32; 4]) -> f32 {
    let shift = (r[2] - 0.5) * 0.05;
    let mut velocity = smoother_step_velocity(0.13 + shift, 0.28 + shift, phase) * 0.16;
    velocity += smoother_step_velocity(0.41 - shift, 0.58 - shift, phase) * 0.29;
    velocity += smoother_step_velocity(0.68 + shift, 0.91 + shift, phase) * 0.55;
    (velocity / 4.6).clamp(0.0, 1.0)
}

fn drop_path(progress: f32, start: f32, r: [f32; 4]) -> f32 {
    let phase = r[3] * TAU;
    let wave = (progress * mix(4.0, 7.0, r[2]) + phase).sin() - phase.sin();
    let drift = (r[1] - 0.5) * 0.12 * progress;
    (start + drift + wave * mix(0.012, 0.035, r[0])).clamp(0.2, 0.8)
}

/// `movingDrop(local, cell + offset, ...)`.
fn moving_drop(
    local: V2,
    cell: V2,
    offset: V2,
    seed: f32,
    density: f32,
    time: f32,
    cycle_rate: f32,
) -> DropSurface {
    let r = drop_random(cell, offset, seed);

    let presence = step_hash(1.0 - density, r[3]);
    if presence <= 0.0 {
        return DropSurface::default();
    }
    let phase_offset = hash_sum(&[cell, offset, v2(seed + 43.17, 71.53)]);
    let rate_hash = hash_sum(&[cell, offset, v2(seed + 81.31, 19.47)]) * 3.0;
    guard((rate_hash - rate_hash.round()) * 0.1);
    let rate = (0.75 + rate_hash.floor() * 0.25) * cycle_rate;
    let phase = fract_g(time * rate + phase_offset);
    let progress = stick_slip_progress(phase, r);
    let sliding = slide_amount(phase, r);

    let start_x = mix(0.23, 0.77, r[0]);
    let start_y = mix(0.45, 0.82, r[1]);
    let travel = mix(0.42, 0.82, r[2]);
    let center = v2(drop_path(progress, start_x, r), start_y - travel * progress);

    let landing = smoother_step(0.0, 0.035, phase);
    let impact = pulse(0.0, 0.014, 0.035, 0.075, phase);
    let drain = smoother_step(0.9, 0.975, phase);
    let body_life = landing * (1.0 - smoother_step(0.955, 0.985, phase));
    let scale = mix(0.58, 1.0, landing) * (1.0 + impact * 0.12) * mix(1.0, 0.28, drain);

    let base_radius = v2(mix(0.11, 0.17, r[2]), mix(0.075, 0.12, r[0]));
    let radius = base_radius * v2(mix(1.0, 0.82, sliding), mix(1.0, 1.24, sliding)) * scale;
    let body_offset = local - center;
    let vertical_position = body_offset.y / radius.y;
    let taper = mix(1.05, 0.58, smoothstep(-0.75, 0.95, vertical_position));
    let body = spherical_cap(v2(body_offset.x / (radius.x * taper), vertical_position))
        * body_life
        * mix(1.0, 0.42, drain);

    let historical = (start_y - local.y) / travel;
    let trail_window = smoothstep(-0.015, 0.015, historical)
        * (1.0 - smoothstep((progress - 0.015).max(0.0), progress + 0.015, historical));
    let trail_progress = historical.clamp(0.0, progress);
    let trail_x = drop_path(trail_progress, start_x, r);
    let trail_width = mix(
        base_radius.x * 0.13,
        base_radius.x * 0.27,
        (trail_progress / progress.max(0.001)).clamp(0.0, 1.0),
    );
    let trail_distance = (local.x - trail_x).abs() / trail_width.max(0.001);
    let trail_profile = (1.0 - trail_distance * trail_distance).max(0.0).sqrt();
    let trail_age = mix(
        0.35,
        1.0,
        (trail_progress / progress.max(0.001)).clamp(0.0, 1.0),
    );
    let breakup = mix(
        0.42,
        1.0,
        smoothstep(-0.35, 0.2, ((local.y + r[2]) * 47.0).sin()),
    );
    let trail_life =
        landing * (1.0 - smoother_step(0.965, 1.0, phase)) * smoother_step(0.025, 0.12, progress);
    let trail = trail_profile * trail_window * trail_age * breakup * trail_life * 0.24;

    let satellite_progress = progress * mix(0.28, 0.62, r[2]);
    let satellite_center = v2(
        drop_path(satellite_progress, start_x, r),
        start_y - travel * satellite_progress,
    );
    let satellite_radius = base_radius * mix(0.18, 0.29, r[1]);
    let satellite = spherical_cap((local - satellite_center) / satellite_radius) * trail_life * 0.5;

    let height = body.max(trail.max(satellite));
    let clarity = (smoothstep(0.04, 0.34, body) * 0.76)
        .max((smoothstep(0.015, 0.2, trail) * 0.42).max(smoothstep(0.04, 0.35, satellite) * 0.54));
    DropSurface { height, clarity }
}

fn moving_rain_layer(
    position: V2,
    seed: f32,
    density: f32,
    time: f32,
    cycle_rate: f32,
) -> DropSurface {
    let column = floor_g(position.x / DROP_CELL_SIZE.x);
    let column_shift = hash(v2(column, seed + 9.71));
    let grid_position = position / DROP_CELL_SIZE + v2(0.0, column_shift);
    let cell = v2(floor_g(grid_position.x), floor_g(grid_position.y));
    let local = v2(fract(grid_position.x), fract(grid_position.y));

    let drop = moving_drop(local, cell, V2::default(), seed, density, time, cycle_rate);
    let mut from_above = DropSurface::default();
    guard(local.y - 0.4);
    if local.y > 0.4 {
        from_above = moving_drop(
            local - v2(0.0, 1.0),
            cell,
            v2(0.0, 1.0),
            seed,
            density,
            time,
            cycle_rate,
        );
    }
    combine(drop, from_above)
}

fn rain_layer(position: V2, seed: f32, density: f32, time: f32, cycle_rate: f32) -> DropSurface {
    if time <= 0.0 {
        return static_rain_layer(position, seed, density);
    }
    moving_rain_layer(position, seed, density, time, cycle_rate)
}

fn bead_layer(position: V2, seed: f32, density: f32, time: f32) -> DropSurface {
    let cell = v2(floor_g(position.x), floor_g(position.y));
    let local = v2(fract(position.x), fract(position.y));
    let r = drop_random(cell, V2::default(), seed);

    let presence = step_hash(1.0 - density, r[3]);
    if presence <= 0.0 {
        return DropSurface::default();
    }
    let center = mix2(V2::splat(0.2), V2::splat(0.8), v2(r[0], r[1]));
    let radius = mix(0.08, 0.19, r[2] * r[2]);
    let radii = v2(
        radius * mix(0.82, 1.08, r[0]),
        radius * mix(0.9, 1.22, r[1]),
    );
    let amplitude = mix(0.42, 0.78, r[2]);

    if time <= 0.0 {
        let height = spherical_cap((local - center) / radii) * amplitude;
        return DropSurface {
            height,
            clarity: smoothstep(0.04, 0.36, height) * 0.46,
        };
    }

    let behavior = hash_sum(&[cell, v2(seed + 57.91, 13.37)]);
    let persistent = step_hash(0.48, behavior);
    let phase_offset = hash_sum(&[cell, v2(seed + 23.73, 89.11)]);
    let rate_hash = hash_sum(&[cell, v2(seed + 67.19, 31.43)]) * 3.0;
    guard((rate_hash - rate_hash.round()) * 0.1);
    let rate = 0.75 + rate_hash.floor() * 0.25;
    let phase = fract_g(time * rate + phase_offset);

    let landing = smoother_step(0.0, 0.03, phase);
    let impact = pulse(0.0, 0.012, 0.03, 0.07, phase) * (1.0 - persistent);
    let transient_life = landing * (1.0 - smoother_step(0.84, 1.0, phase));
    let life = mix(transient_life, 1.0, persistent);
    let mut transient_radius_scale = mix(0.48, 1.0, landing) * (1.0 + impact * 0.16);
    let edge_distance = center
        .x
        .min(1.0 - center.x)
        .min(center.y.min(1.0 - center.y));
    let maximum_radius = radii.x.max(radii.y);
    let persistent_radius_scale = (edge_distance / maximum_radius.max(0.001)).min(1.0);
    transient_radius_scale =
        transient_radius_scale.min(edge_distance / (maximum_radius * 1.7).max(0.001));
    let radius_scale = mix(transient_radius_scale, persistent_radius_scale, persistent);

    let normalized = (local - center) / (radii * radius_scale.max(0.16));
    let body = spherical_cap(normalized) * life;
    let ring_distance = (normalized.length() - 1.4).abs();
    let ring = (1.0 - smoothstep(0.1, 0.26, ring_distance)) * impact * 0.08;

    let height = body.max(ring) * amplitude;
    let clarity = (smoothstep(0.04, 0.36, body * amplitude) * 0.48)
        .max(smoothstep(0.01, 0.06, ring * amplitude) * 0.16);
    DropSurface { height, clarity }
}

/// `drops_surface(position)`.
pub fn drops_surface(position: V2, time: f32) -> DropSurface {
    let large = rain_layer(position, 3.17, 0.55, time, 0.45);
    let mut small = rain_layer(position * 1.43 + v2(0.37, 1.91), 17.83, 0.35, time, 1.0);
    let beads = bead_layer(position * 1.75 + v2(4.13, 2.71), 31.41, 0.36, time);

    small.height *= 0.78;
    small.clarity *= 0.74;
    combine(large, combine(small, beads))
}

/// The drops pattern position of a fragment (y up from `dropsPosition`).
pub fn drops_position(frag: V2, drops_position: V2, glass_size: f32) -> V2 {
    let f = frag - drops_position;
    v2(f.x, -f.y) / glass_size
}

/// dropsfinish.frag's normal (`gradient`, before drops_finish's clamp) at
/// pixel (`x`, `y`).
pub fn drops_normal(mode: Derivatives, x: u32, y: u32, dp: V2, gs: f32, time: f32) -> V2 {
    let position = drops_position(frag_coord(x, y), dp, gs);
    let surface = drops_surface(position, time);
    let gradient = if time <= 0.0 {
        let height = |f: V2| drops_surface(drops_position(f, dp, gs), time).height;
        v2(ddx(mode, x, y, &height), ddy(mode, x, y, &height))
    } else {
        let pixel_step = 1.0 / gs;
        let horizontal = drops_surface(position + v2(pixel_step, 0.0), time).height;
        let vertical = drops_surface(position - v2(0.0, pixel_step), time).height;
        v2(horizontal - surface.height, vertical - surface.height)
    };
    gradient * (gs * 0.16)
}

// ---------------------------------------------------------------------------
// Aurora
// ---------------------------------------------------------------------------

/// `aurora_surface(position)`: (height, curtain, colour mix).
pub fn aurora_surface(position: V2, time: f32) -> [f32; 3] {
    let vertical_warp =
        (position.y * 0.19 - time).sin() * 0.78 + (position.y * 0.43 + time * 2.0).sin() * 0.24;
    let warped_x = position.x + vertical_warp;
    let broad_phase = warped_x * 0.58 + time;
    let narrow_phase = warped_x * 1.07 - time * 2.0 + (position.y * 0.13 + time).sin() * 0.42;
    let mut broad = 0.5 + 0.5 * broad_phase.sin();
    let mut narrow = 0.5 + 0.5 * narrow_phase.sin();
    broad *= broad;
    narrow *= narrow;

    let vertical_light =
        0.72 + 0.28 * (position.y * 0.27 - time * 2.0 + (warped_x * 0.21).sin()).sin();
    let curtain = ((broad * 0.72 + narrow * 0.38) * vertical_light).clamp(0.0, 1.0);
    let color_mix = 0.5 + 0.5 * (warped_x * 0.31 - position.y * 0.09 + time * 3.0).sin();
    let height = broad * 0.68 + narrow * 0.31 + vertical_light * 0.1;
    [height, curtain, color_mix]
}

/// The aurora finish's parameters.
#[derive(Clone, Copy, Debug)]
pub struct AuroraModel {
    pub glass_position: V2,
    pub glass_size: f32,
    pub time: f32,
    pub refraction: f32,
    pub roughness: f32,
    pub intensity: f32,
    /// `aurora_color1` and `aurora_color2` as bound (linear, premultiplied).
    pub color1: [f32; 4],
    pub color2: [f32; 4],
    pub tf: TransferFunction,
}

/// aurorafinish.frag at pixel (`x`, `y`).
pub fn aurora(mode: Derivatives, x: u32, y: u32, backdrop: &Backdrop, m: &AuroraModel) -> [f32; 3] {
    let position = glass_position(frag_coord(x, y), m.glass_position, m.glass_size);
    let surface = aurora_surface(position, m.time);
    let height =
        |f: V2| aurora_surface(glass_position(f, m.glass_position, m.glass_size), m.time)[0];
    let mut normal = v2(ddx(mode, x, y, &height), ddy(mode, x, y, &height)) * (m.glass_size * 0.75);
    normal = clamp_unit(normal);

    let color = backdrop.sample(x as f32 + 0.5 + m.refraction * normal.x);
    let palette: [f32; 4] = std::array::from_fn(|i| mix(m.color1[i], m.color2[i], surface[2]));
    let amount = (m.intensity * surface[1]).clamp(0.0, 1.0);
    let emboss = normal.dot(LIGHT_DIRECTION);
    std::array::from_fn(|i| {
        let mut linear = to_linear(color[i] / 1.0f32.max(0.001), m.tf);
        linear = mix(
            linear,
            palette[i] / palette[3].max(0.001),
            amount * palette[3] * 0.3,
        );
        linear += palette[i] * amount * 0.035;
        linear *= 1.0 + emboss * m.roughness * 0.08;
        from_linear(linear.max(0.0), m.tf)
    })
}

// ---------------------------------------------------------------------------
// Acrylic
// ---------------------------------------------------------------------------

/// The acrylic finish's parameters (`AcrylicParams` as bound) and the target's size.
#[derive(Clone, Copy, Debug)]
pub struct AcrylicModel {
    pub extent: [f32; 4],
    pub tint: [f32; 4],
    pub radius: f32,
    pub rounding_power: f32,
    pub refraction: f32,
    pub bulb: f32,
    pub clarity: f32,
    pub aberration: f32,
    pub strength: f32,
    pub luminance_scale: f32,
    pub tf: TransferFunction,
    pub texture_size: V2,
}

fn acrylic_length(value: V2, power: f32) -> f32 {
    let value = value.abs();
    (value.x.powf(power) + value.y.powf(power)).powf(1.0 / power)
}

fn rounded_box_sdf(position: V2, half_size: V2, radius: f32, power: f32) -> f32 {
    let radius = radius.clamp(0.0, half_size.min_component());
    let offset = position.abs() - (half_size - V2::splat(radius));
    let outside = offset.max(V2::default());
    let corner_distance = if outside.x > 0.0 || outside.y > 0.0 {
        acrylic_length(outside, power)
    } else {
        0.0
    };
    corner_distance + offset.x.max(offset.y).min(0.0) - radius
}

fn smootherstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let progress = ((value - edge0) / (edge1 - edge0).max(0.0001)).clamp(0.0, 1.0);
    progress * progress * progress * (progress * (progress * 6.0 - 15.0) + 10.0)
}

fn nested_rounded_box_sdf(position: V2, half_size: V2, radius: f32, power: f32, inset: f32) -> f32 {
    let nested_half_size = (half_size - V2::splat(inset)).max(V2::splat(0.001));
    let nested_radius = radius.clamp(0.0, nested_half_size.min_component());
    rounded_box_sdf(position, nested_half_size, nested_radius, power)
}

fn rounded_profile_depth(
    position: V2,
    half_size: V2,
    radius: f32,
    power: f32,
    width: f32,
    boundary_sdf: f32,
) -> f32 {
    guard(boundary_sdf);
    if boundary_sdf >= 0.0 {
        return 0.0;
    }

    let full = nested_rounded_box_sdf(position, half_size, radius, power, width);
    guard(full);
    if full <= 0.0 {
        return width;
    }

    let mut lower = 0.0f32;
    let mut upper = width;
    for _ in 0..8 {
        let middle = (lower + upper) * 0.5;
        let sdf = nested_rounded_box_sdf(position, half_size, radius, power, middle);
        guard(sdf);
        if sdf <= 0.0 {
            lower = middle;
        } else {
            upper = middle;
        }
    }
    (lower + upper) * 0.5
}

fn rounded_profile_normal(position: V2, half_size: V2, radius: f32, power: f32, inset: f32) -> V2 {
    let nested_half_size = (half_size - V2::splat(inset)).max(V2::splat(0.001));
    let nested_radius = radius.clamp(0.0, nested_half_size.min_component());
    let corner =
        (position.abs() - (nested_half_size - V2::splat(nested_radius))).max(V2::default());
    let mut gradient;

    guard((corner.x - 0.0001) * 100.0);
    guard((corner.y - 0.0001) * 100.0);
    if corner.x > 0.0001 || corner.y > 0.0001 {
        if power <= 1.0001 {
            gradient = v2(
                if corner.x > 0.0001 { 1.0 } else { 0.0 },
                if corner.y > 0.0001 { 1.0 } else { 0.0 },
            );
        } else {
            gradient = v2(corner.x.powf(power - 1.0), corner.y.powf(power - 1.0));
        }
    } else {
        let edge_distance = nested_half_size - position.abs();
        guard(edge_distance.x - edge_distance.y);
        gradient = if edge_distance.x < edge_distance.y {
            v2(1.0, 0.0)
        } else {
            v2(0.0, 1.0)
        };
    }

    guard(position.x);
    guard(position.y);
    gradient = gradient * v2(sign(position.x), sign(position.y));
    gradient / gradient.length().max(0.0001)
}

fn available_texture_travel(origin: V2, direction: V2, minimum: V2, maximum: V2) -> f32 {
    let mut travel = 1e10f32;

    if direction.x > 0.000001 {
        travel = travel.min((maximum.x - origin.x) / direction.x);
    } else if direction.x < -0.000001 {
        travel = travel.min((minimum.x - origin.x) / direction.x);
    }

    if direction.y > 0.000001 {
        travel = travel.min((maximum.y - origin.y) / direction.y);
    } else if direction.y < -0.000001 {
        travel = travel.min((minimum.y - origin.y) / direction.y);
    }

    travel.max(0.0)
}

impl AcrylicModel {
    fn half_size(&self) -> V2 {
        v2(self.extent[2], self.extent[3]) * 0.5
    }

    fn position(&self, frag: V2) -> V2 {
        let half_size = self.half_size();
        let center = v2(self.extent[0], self.extent[1]) + half_size;
        frag - center
    }

    fn power(&self) -> f32 {
        self.rounding_power.clamp(1.0, 10.0)
    }

    fn boundary_radius(&self) -> f32 {
        self.radius.clamp(0.0, self.half_size().min_component())
    }

    /// `boundary_sdf` at a fragment.
    pub fn boundary_sdf(&self, frag: V2) -> f32 {
        rounded_box_sdf(
            self.position(frag),
            self.half_size(),
            self.boundary_radius(),
            self.power(),
        )
    }
}

/// acrylicfinish.frag's `applyAcrylic(blurred)` at pixel (`x`, `y`) (blurFinish
/// with noise 0 and brightness 1 leaves the colour as it is).
pub fn acrylic(
    mode: Derivatives,
    x: u32,
    y: u32,
    backdrop: &Backdrop,
    m: &AcrylicModel,
) -> [f32; 3] {
    let frag = frag_coord(x, y);
    let blurred = backdrop.sample(frag.x);
    let effect = m.strength.clamp(0.0, 1.0);
    if effect <= 0.0 {
        return blurred;
    }

    let half_size = m.half_size();
    let position = m.position(frag);
    let power = m.power();
    let minimum_half_size = half_size.min_component();
    let boundary_radius = m.boundary_radius();
    let maximum_bulb = (minimum_half_size * 0.8).max(1.0);
    let bulb_width = m.bulb.clamp(1.0, maximum_bulb);

    let boundary_sdf = m.boundary_sdf(frag);
    let antialias = fwidth(mode, x, y, &|f| m.boundary_sdf(f)).max(0.75);
    let shape = 1.0 - smoothstep(-antialias, antialias, boundary_sdf);
    let texcoord_dx = v2(1.0 / m.texture_size.x, 0.0);
    let texcoord_dy = v2(0.0, 1.0 / m.texture_size.y);
    if shape <= 0.0 {
        return blurred;
    }

    let optical_depth = rounded_profile_depth(
        position,
        half_size,
        boundary_radius,
        power,
        bulb_width,
        boundary_sdf,
    );
    let progress = (optical_depth / bulb_width).clamp(0.0, 1.0);
    let clarity_core = smootherstep(0.25, 0.6, progress);
    let curvature = 1.0 - smootherstep(0.0, 1.0, progress);
    let lens_entry = smootherstep(0.0, 0.08, progress);
    let lens_exit = 1.0 - smootherstep(0.16, 1.0, progress);
    let lens = lens_entry * lens_exit;
    let outer_rim = 1.0 - smootherstep(0.0, (bulb_width * 0.07).max(2.0), optical_depth);
    let caustic = smootherstep(0.04, 0.13, progress) * (1.0 - smootherstep(0.22, 0.48, progress));
    let counter_rim =
        smootherstep(0.18, 0.34, progress) * (1.0 - smootherstep(0.42, 0.72, progress));

    let outward =
        rounded_profile_normal(position, half_size, boundary_radius, power, optical_depth);
    let half_texel = v2(0.5, 0.5) / m.texture_size;
    let maximum_uv = V2::splat(1.0) - half_texel;
    let outward_uv = texcoord_dx * outward.x + texcoord_dy * outward.y;
    let maximum_refraction = m.refraction.max(0.0);
    let uv = frag / m.texture_size;
    let available_travel = available_texture_travel(uv, outward_uv, half_texel, maximum_uv);
    let edge_validity = smoothstep(0.0, maximum_refraction + 1.0, available_travel);
    let safe_refraction =
        (maximum_refraction * edge_validity).min((available_travel - 0.5).max(0.0));
    let displacement = outward * (safe_refraction * lens * effect);
    let aberration = m.aberration.clamp(0.0, 0.25);
    let red_x = frag.x + displacement.x;
    let green_x = frag.x + displacement.x * (1.0 - aberration * 0.5);
    let blue_x = frag.x + displacement.x * (1.0 - aberration);

    let linear = |c: [f32; 3]| c.map(|v| to_linear(v / 1.0f32.max(0.001), m.tf));
    let blurred_linear = linear(blurred);
    let mut acrylic_linear = blurred_linear;
    if lens > 0.0001 && safe_refraction > 0.0001 {
        let displaced = linear(backdrop.sample(green_x));
        acrylic_linear = mix3(
            acrylic_linear,
            displaced,
            effect * curvature * edge_validity,
        );
    }

    let fresnel_transmission = mix(1.0, 0.84, curvature);
    let clarity = m.clarity.clamp(0.0, 1.0) * effect * fresnel_transmission * clarity_core;
    if clarity > 0.0001 {
        let mut refracted = linear(backdrop.sample(green_x));
        if aberration > 0.0001 && lens > 0.0001 && safe_refraction > 0.0001 {
            refracted[0] = linear(backdrop.sample(red_x))[0];
            refracted[2] = linear(backdrop.sample(blue_x))[2];
        }
        acrylic_linear = mix3(acrylic_linear, refracted, clarity);
    }

    let tint = [m.tint[0], m.tint[1], m.tint[2]];
    let thickness = mix(0.34, 1.0, curvature);
    let transmission = (-m.tint[3] * effect * thickness).exp();
    for i in 0..3 {
        acrylic_linear[i] = acrylic_linear[i] * transmission + tint[i] * (1.0 - transmission);
    }

    let surface_normal = normalize3([
        outward.x * curvature * 2.15,
        outward.y * curvature * 2.15,
        1.0,
    ]);
    let light = normalize3([LIGHT_DIRECTION.x, LIGHT_DIRECTION.y, 0.72]);
    let halfway = normalize3([light[0], light[1], light[2] + 1.0]);
    let one_minus_nv = 1.0 - surface_normal[2].max(0.0);
    let fresnel = 0.0204 + 0.9796 * one_minus_nv.powf(5.0);
    let specular = dot3(surface_normal, halfway).max(0.0).powf(40.0);
    let directional = outward.dot(LIGHT_DIRECTION);
    let backdrop_luma = dot3(acrylic_linear, [0.2126, 0.7152, 0.0722]);
    let normalized_luma = (backdrop_luma / m.luminance_scale.max(0.001)).clamp(0.0, 1.0);
    let mut highlight = outer_rim * (0.045 + 0.12 * directional.max(0.0));
    highlight += caustic * (0.035 + 0.08 * directional.max(0.0));
    highlight += curvature * (0.08 * fresnel + 0.13 * specular);
    highlight *= effect * mix(1.0, 0.4, normalized_luma);

    let mut shadow = outer_rim * 0.09 * (-directional).max(0.0)
        + counter_rim * (0.025 + 0.05 * (-directional).max(0.0));
    shadow *= effect * mix(0.45, 1.0, normalized_luma);
    let acrylic: [f32; 3] = std::array::from_fn(|i| {
        let v =
            acrylic_linear[i] * (1.0 - shadow) + mix(m.luminance_scale, tint[i], 0.08) * highlight;
        from_linear(v.max(0.0), m.tf)
    });
    mix3(blurred, acrylic, shape)
}

// ---------------------------------------------------------------------------
// Water
// ---------------------------------------------------------------------------

/// A bilinear sample of an `w` x `h` single-channel texture at `uv`
/// (clamped to the edge), `texel(i, j)` giving texel (i, j)'s value.
pub fn bilinear(uv: V2, w: u32, h: u32, texel: &dyn Fn(i32, i32) -> f32) -> f32 {
    let x = uv.x * w as f32 - 0.5;
    let y = uv.y * h as f32 - 0.5;
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |i: f32, j: f32| {
        texel(
            (i as i32).clamp(0, w as i32 - 1),
            (j as i32).clamp(0, h as i32 - 1),
        )
    };
    let top = mix(at(x0, y0), at(x0 + 1.0, y0), fx);
    let bottom = mix(at(x0, y0 + 1.0), at(x0 + 1.0, y0 + 1.0), fx);
    mix(top, bottom, fy)
}

/// waterfinish.frag's displacement in pixels at pixel (`x`, `y`) of a `width`
/// x `height` target, the water extent being the whole target, from the state
/// texture's heights (`height(i, j)`: texel (i, j)'s decoded height).
pub fn water_displacement(
    x: u32,
    y: u32,
    width: f32,
    height: f32,
    state_size: (u32, u32),
    refraction: f32,
    state_height: &dyn Fn(i32, i32) -> f32,
) -> V2 {
    let water_uv = frag_coord(x, y) / v2(width, height);
    let texel = v2(1.0 / state_size.0 as f32, 1.0 / state_size.1 as f32);
    let sample = |uv: V2| {
        let uv = v2(uv.x.clamp(0.0, 1.0), uv.y.clamp(0.0, 1.0));
        bilinear(uv, state_size.0, state_size.1, state_height)
    };
    let left = sample(water_uv - v2(texel.x, 0.0));
    let right = sample(water_uv + v2(texel.x, 0.0));
    let up = sample(water_uv - v2(0.0, texel.y));
    let down = sample(water_uv + v2(0.0, texel.y));
    let mut gradient = v2(left - right, up - down);
    let length = gradient.length();
    if length > 1.0 {
        gradient = gradient / length;
    }
    gradient * refraction
}

// ---------------------------------------------------------------------------
// Fluid jar
// ---------------------------------------------------------------------------

/// A particle as fluidJar.glsl's `FluidJarParticle` holds it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FluidParticle {
    pub position: V2,
    pub velocity: V2,
    pub pressure: f32,
    pub density: f32,
    pub smooth_scale: f32,
    pub divergence: f32,
    pub data: [f32; 4],
}

impl FluidParticle {
    /// `fluid_jar_save_particle(particle, field)`.
    pub fn field(&self, field: usize) -> [f32; 4] {
        match field {
            0 => [
                self.position.x,
                self.position.y,
                self.velocity.x,
                self.velocity.y,
            ],
            1 => [
                self.pressure,
                self.density,
                self.smooth_scale,
                self.divergence,
            ],
            2 => self.data,
            _ => [0.0; 4],
        }
    }

    /// The particle as the half-float particle buffer stores it.
    pub fn stored(&self) -> FluidParticle {
        let h = |v: f32| f16_round(v);
        FluidParticle {
            position: v2(h(self.position.x), h(self.position.y)),
            velocity: v2(h(self.velocity.x), h(self.velocity.y)),
            pressure: h(self.pressure),
            density: h(self.density),
            smooth_scale: h(self.smooth_scale),
            divergence: h(self.divergence),
            data: self.data.map(h),
        }
    }
}

/// `v` rounded to the nearest half float (ties to even), as a float.
pub fn f16_round(v: f32) -> f32 {
    if v == 0.0 || !v.is_finite() {
        return v;
    }
    let exponent = v.abs().log2().floor().max(-14.0);
    let ulp = 2f32.powi(exponent as i32 - 10);
    (v / ulp).round_ties_even() * ulp
}

/// One unit in the last place of the half float nearest `v`.
pub fn f16_ulp(v: f32) -> f32 {
    let exponent = if v == 0.0 {
        -14.0
    } else {
        v.abs().log2().floor().max(-14.0)
    };
    2f32.powi(exponent as i32 - 10)
}

/// fluidjarinit.frag: particle `id` of `count` in a `grid` of a jar of
/// `resolution`.
pub fn fluid_jar_init(id: i32, count: i32, grid: (i32, i32), resolution: V2) -> FluidParticle {
    let cell = (id % grid.0, id / grid.0);
    let spacing = resolution / v2(grid.0 as f32, grid.1 as f32);
    let mut position = (v2(cell.0 as f32, cell.1 as f32) + V2::splat(0.5)) * spacing;
    let partial_row_count = count % grid.0;
    if partial_row_count > 0 && cell.1 == count / grid.0 {
        position.x += 0.5 * (grid.0 - partial_row_count) as f32 * spacing.x;
    }
    let material_a = 0.5
        + 0.25 * position.dot(v2(0.17, 0.11)).sin()
        + 0.25 * (position.dot(v2(-0.09, 0.23)) + 1.7).sin();
    let material_b = 0.5
        + 0.25 * (position.dot(v2(-0.13, 0.07)) + 0.8).sin()
        + 0.25 * (position.dot(v2(0.05, 0.19)) + 2.4).sin();
    let shape_a = fluid_jar_hash13([id as f32 + 0.37, 1.73, 4.91]);
    let shape_b = fluid_jar_hash13([id as f32 + 2.11, 5.29, 0.83]);
    FluidParticle {
        position,
        velocity: V2::default(),
        pressure: 0.0,
        density: 5.0,
        smooth_scale: 1.0,
        divergence: 0.0,
        data: [
            material_a.clamp(0.0, 1.0),
            material_b.clamp(0.0, 1.0),
            shape_a,
            shape_b,
        ],
    }
}

fn fluid_jar_squared(value: f32) -> f32 {
    value * value + 1e-2
}

/// `FLUID_JAR_PI` (3.14159265, which is π in single precision).
const FLUID_JAR_PI: f32 = std::f32::consts::PI;

fn fluid_jar_kernel(distance: f32, scale: f32) -> f32 {
    (-fluid_jar_squared(distance / scale)).exp() / (FLUID_JAR_PI * fluid_jar_squared(scale))
}

/// fluidJar.glsl's `fluid_jar_resolve_boundaries`.
fn fluid_jar_resolve_boundaries(p: &mut FluidParticle, resolution: V2, wall: [f32; 4], mass: f32) {
    let restitution = (0.12 / mass.max(0.1).sqrt()).clamp(0.02, 0.4);
    let left = 2.0f32.min(resolution.x * 0.5);
    let right = (resolution.x - 2.0).max(left);
    let bottom = 2.0f32.min(resolution.y);
    let top = bottom.max(resolution.y);

    if p.position.x < left {
        p.position.x = left;
        if p.velocity.x < wall[0] {
            p.velocity.x = wall[0] - restitution * (p.velocity.x - wall[0]);
        }
    }
    if p.position.x > right {
        p.position.x = right;
        if p.velocity.x > wall[1] {
            p.velocity.x = wall[1] - restitution * (p.velocity.x - wall[1]);
        }
    }
    if p.position.y < bottom {
        p.position.y = bottom;
        if p.velocity.y < wall[2] {
            p.velocity.y = wall[2] - restitution * (p.velocity.y - wall[2]);
        }
    }
    if p.position.y > top {
        p.position.y = top;
        if p.velocity.y > wall[3] {
            p.velocity.y = wall[3] - restitution * (p.velocity.y - wall[3]);
        }
    }
}

/// fluidjarstep.frag for `particle` with its reciprocal `neighbours` (from
/// the particle buffer the step reads), still walls, `dt` and `mass`.
pub fn fluid_jar_step(
    particle: &FluidParticle,
    neighbours: &[FluidParticle],
    resolution: V2,
    dt: f32,
    mass: f32,
) -> FluidParticle {
    let mut p = *particle;
    let mut force = v2(0.0, -0.001);
    let scale = 0.21 / 0.036;
    let mut divergence = 0.0;
    let mut density = fluid_jar_kernel(0.0, scale);
    let mut average_material = v2(p.data[0], p.data[1]);
    let mut neighbour_count = 1.0;

    for n in neighbours {
        let delta = n.position - p.position;
        let distance = delta.length();
        let velocity_delta = n.velocity - p.velocity;
        let direction = delta / (distance + 0.001);
        let kernel = fluid_jar_kernel(distance, scale);
        let projection = direction.dot(velocity_delta);
        let pressure_force = direction
            * (-(n.pressure / fluid_jar_squared(n.density)
                + p.pressure / fluid_jar_squared(p.density))
                * kernel);
        divergence += projection * kernel;
        density += kernel;
        average_material = average_material + v2(n.data[0], n.data[1]);
        let viscosity =
            direction * (1.4 * (3.0 + 3.0 * velocity_delta.length()) * projection * kernel);
        force = force + pressure_force / mass + viscosity;
        neighbour_count += 1.0;
    }

    p.density = density;
    p.divergence = divergence;
    p.smooth_scale = 0.0;
    let water_pressure = 0.035 * 0.036 * ((p.density / 0.036).abs().powf(7.0) - 1.0);
    p.pressure = water_pressure.clamp(0.0, 0.04);
    p.velocity = p.velocity + force * dt;
    let damping = 0.5 * (8.0 * (p.velocity.length() - 1.5)).tanh() + 0.5;
    p.velocity = p.velocity - p.velocity * damping;
    p.position = p.position + p.velocity * dt;
    fluid_jar_resolve_boundaries(&mut p, resolution, [0.0; 4], mass);
    let average = average_material / neighbour_count;
    p.data[0] = mix(p.data[0], average.x, 0.003);
    p.data[1] = mix(p.data[1], average.y, 0.003);
    p
}
