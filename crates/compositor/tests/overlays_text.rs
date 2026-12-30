// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit overlays): text and images as the
// overlays draw them, on hypertk-text and hypertk-image instead of pango and
// cairo, and the asynchronous resource gatherer.
//
// The fonts are the fixture of overlays_support: a font of squares whose
// geometry follows from its header comment, so that every expected pixel below
// is derived by hand from the font's metrics (ascender 800, descender 200,
// advance 600 per 1000 units, ink 100..500 by 0..700) and the layout rules the
// text engine states, never taken from a run. Files go under
// CARGO_TARGET_TMPDIR only.

mod overlays_support;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use hyperwm_compositor::render::async_resource_gatherer::{
    AsyncResourceGatherer, IAsyncResource, ImageResource, ResourceAsset, ResourceCore,
    TextAlignmentMode, TextResource, TextResourceData, WorkerEnv,
};
use hyperwm_compositor::render::text_engine::{FontSource, TextEngine, TextEngineShared, TextSpec};
use hyperwm_utils::math::Vector2D;

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("overlays-text-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    dir
}

fn engine(name: &str) -> TextEngine {
    TextEngine::new(&FontSource::Dirs(vec![overlays_support::font_dir(
        &scratch(name),
    )]))
}

/// A spec with `render_text`'s shape: plain text, the fixture's family, white, 20 px.
fn spec(text: &str) -> TextSpec {
    TextSpec {
        text: text.to_owned(),
        markup: false,
        family_list: true,
        font: overlays_support::FAMILY.to_owned(),
        size_px: 20.0,
        color: [1.0, 1.0, 1.0, 1.0],
        weight: None,
        italic: None,
        align: TextAlignmentMode::Left,
        max_width: None,
        max_height: None,
        ellipsize: false,
        max_lines: None,
        wrap_chars: false,
        ink_extents: false,
    }
}

fn size(asset: &ResourceAsset) -> (u32, u32) {
    (asset.pixel_size.x as u32, asset.pixel_size.y as u32)
}

/// The B, G, R, A bytes of pixel (`x`, `y`).
fn px(asset: &ResourceAsset, x: u32, y: u32) -> [u8; 4] {
    let i = (y * asset.stride + x * 4) as usize;
    [
        asset.pixels[i],
        asset.pixels[i + 1],
        asset.pixels[i + 2],
        asset.pixels[i + 3],
    ]
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// Whether every pixel of the asset is `WHITE` inside one of `ink` (x from, x to, y from, y to) and `CLEAR` elsewhere.
fn assert_ink(asset: &ResourceAsset, ink: &[(u32, u32, u32, u32)]) {
    let (w, h) = size(asset);
    for y in 0..h {
        for x in 0..w {
            let inside = ink
                .iter()
                .any(|&(x0, x1, y0, y1)| x >= x0 && x < x1 && y >= y0 && y < y1);
            assert_eq!(
                px(asset, x, y),
                if inside { WHITE } else { CLEAR },
                "pixel ({x}, {y})"
            );
        }
    }
}

#[test]
fn text_is_as_large_as_its_lines_and_square_glyphs_land_on_the_baseline() {
    let mut e = engine("lines");
    // 20 px: ascent 16, descent 4, a line 20 px high; a glyph advances 12 px and its ink spans pen + 2 .. pen + 10 by
    // baseline - 14 .. baseline = rows 2..16. "AB": 24 px wide.
    let asset = e.render(&spec("AB"));
    assert_eq!(size(&asset), (24, 20));
    assert_eq!(asset.stride, 24 * 4);
    assert_ink(&asset, &[(2, 10, 2, 16), (14, 22, 2, 16)]);

    // 30 px: ascent 24, descent 6, advance 18, ink pen + 3 .. pen + 15, rows 24 - 21 .. 24.
    let mut big = spec("A");
    big.size_px = 30.0;
    let asset = e.render(&big);
    assert_eq!(size(&asset), (18, 30));
    assert_ink(&asset, &[(3, 15, 3, 24)]);

    // A space is an advance without ink.
    let asset = e.render(&spec("A A"));
    assert_eq!(size(&asset), (36, 20));
    assert_ink(&asset, &[(2, 10, 2, 16), (26, 34, 2, 16)]);

    // An empty text is nothing.
    let asset = e.render(&spec(""));
    assert_eq!(size(&asset), (0, 0));
    assert!(asset.pixels.is_empty());
}

#[test]
fn colours_are_premultiplied_and_pixels_are_blue_green_red_alpha() {
    let mut e = engine("colours");
    let mut red = spec("A");
    red.color = [1.0, 0.0, 0.0, 1.0];
    let asset = e.render(&red);
    assert_eq!(px(&asset, 5, 5), [0, 0, 255, 255]);
    assert_eq!(px(&asset, 0, 0), CLEAR);

    // Half alpha: every channel is the colour times 128 / 255 (round(0.5 * 255) = 128).
    let mut half = spec("A");
    half.color = [0.0, 1.0, 1.0, 0.5];
    let asset = e.render(&half);
    assert_eq!(px(&asset, 5, 5), [128, 128, 0, 128]);

    // A colour in between: 0.2 -> 51, 0.6 -> 153 (round(c * 255)).
    let mut mixed = spec("A");
    mixed.color = [0.2, 0.4, 0.6, 1.0];
    let asset = e.render(&mixed);
    assert_eq!(px(&asset, 5, 5), [153, 102, 51, 255]);
}

#[test]
fn glyphs_sit_on_quarter_pixel_positions() {
    let mut e = engine("subpixel");
    // 21 px: advance 12.6; the second glyph's pen is at 12.6, which bins to 12.5 (round(12.6 * 4) = 50 quarters). Its
    // ink starts 2.1 px after the pen, at 14.6 and ends at 12.5 + 10.5 = 23.0; the first column, x = 14, is covered
    // 0.4 (round(0.4 * 255) = 102). The first glyph's ink is 2.1 .. 10.5: column 2 is covered 0.9 (230), column 10 0.5 (128).
    let mut s = spec("AA");
    s.size_px = 21.0;
    let asset = e.render(&s);
    let row = 6;
    let near = |a: [u8; 4], coverage: f32| {
        let expected = (coverage * 255.0).round();
        (f32::from(a[3]) - expected).abs() <= 1.0 && a[0] == a[3]
    };
    assert!(near(px(&asset, 2, row), 0.9), "{:?}", px(&asset, 2, row));
    assert!(near(px(&asset, 3, row), 1.0));
    assert!(near(px(&asset, 10, row), 0.5), "{:?}", px(&asset, 10, row));
    assert!(near(px(&asset, 11, row), 0.0));
    assert!(near(px(&asset, 14, row), 0.4), "{:?}", px(&asset, 14, row));
    assert!(near(px(&asset, 15, row), 1.0));
    assert!(near(px(&asset, 22, row), 1.0));
    assert!(near(px(&asset, 23, row), 0.0));
}

#[test]
fn a_text_resource_sizes_in_points_and_ignores_the_alpha_of_its_colour() {
    let mut e = engine("resource");
    // pango_font_description_set_size takes points and pangocairo is at 96 dpi: 15 pt are 20 px.
    let data = TextResourceData {
        text: "A".to_owned(),
        font: overlays_support::FAMILY.to_owned(),
        font_size: 15,
        color: [1.0, 1.0, 1.0, 0.2],
        ..TextResourceData::default()
    };
    let s = data.spec();
    assert_eq!(s.size_px, 20.0);
    assert_eq!(
        s.color,
        [1.0, 1.0, 1.0, 1.0],
        "as_rgb() leaves the alpha out"
    );
    assert!(s.markup);
    assert_eq!((s.weight, s.italic), (None, None));

    let asset = e.render(&s);
    assert_eq!(size(&asset), (12, 20));
    assert_ink(&asset, &[(2, 10, 2, 16)]);

    // Weight and italic override the description when they are not negative.
    let s = TextResourceData {
        weight: 700,
        italic: 1,
        ..data.clone()
    }
    .spec();
    assert_eq!((s.weight, s.italic), (Some(700), Some(true)));
    // The limits: a negative component is none, wrapping and ellipsis need a limit.
    let s = TextResourceData {
        max_size: Some(Vector2D::new(100.0, -1.0)),
        ellipsize: true,
        ..data.clone()
    }
    .spec();
    assert_eq!(
        (s.max_width, s.max_height, s.ellipsize, s.wrap_chars),
        (Some(100.0), None, true, true)
    );
    let s = TextResourceData {
        ellipsize: true,
        wrap: true,
        ..data
    }
    .spec();
    assert_eq!(
        (s.max_width, s.ellipsize, s.wrap_chars),
        (None, false, false)
    );
}

#[test]
fn text_wraps_at_the_width_limit() {
    let mut e = engine("wrap");
    // "AA BB" is 60 px wide; with 40 px the second word moves to a second line: two lines of 24 px (the space hangs).
    let mut s = spec("AA BB");
    s.max_width = Some(40.0);
    let asset = e.render(&s);
    assert_eq!(size(&asset), (24, 40));
    assert_ink(
        &asset,
        &[
            (2, 10, 2, 16),
            (14, 22, 2, 16),
            (2, 10, 22, 36),
            (14, 22, 22, 36),
        ],
    );

    // A limit wider than the text changes nothing.
    s.max_width = Some(500.0);
    assert_eq!(size(&e.render(&s)), (60, 20));

    // A paragraph break is a line break without any limit.
    let asset = e.render(&spec("A\nA"));
    assert_eq!(size(&asset), (12, 40));
    assert_ink(&asset, &[(2, 10, 2, 16), (2, 10, 22, 36)]);
}

#[test]
fn text_is_aligned_inside_the_width_limit() {
    let mut e = engine("align");
    // "A" over "AAA": 12 and 36 px; the limit is the natural width, 36. Centred, the short line starts at (36 - 12) / 2 = 12;
    // to the right at 24.
    let mut s = spec("A\nAAA");
    s.max_width = Some(36.0);
    s.align = TextAlignmentMode::Center;
    let asset = e.render(&s);
    assert_eq!(size(&asset), (36, 40));
    assert_ink(
        &asset,
        &[
            (14, 22, 2, 16),
            (2, 10, 22, 36),
            (14, 22, 22, 36),
            (26, 34, 22, 36),
        ],
    );

    s.align = TextAlignmentMode::Right;
    let asset = e.render(&s);
    assert_ink(
        &asset,
        &[
            (26, 34, 2, 16),
            (2, 10, 22, 36),
            (14, 22, 22, 36),
            (26, 34, 22, 36),
        ],
    );

    s.align = TextAlignmentMode::Left;
    let asset = e.render(&s);
    assert_ink(
        &asset,
        &[
            (2, 10, 2, 16),
            (2, 10, 22, 36),
            (14, 22, 22, 36),
            (26, 34, 22, 36),
        ],
    );
}

#[test]
fn ellipsis_cuts_the_end_to_fit_one_line() {
    let mut e = engine("ellipsis");
    // Eight glyphs are 96 px; 50 px fit three glyphs (36) and the ellipsis (the font has none: .notdef, 12 px).
    let mut s = spec("AAAAAAAA");
    s.max_width = Some(50.0);
    s.ellipsize = true;
    s.max_lines = Some(1);
    let asset = e.render(&s);
    assert_eq!(size(&asset), (48, 20));
    assert_ink(&asset, &[(2, 10, 2, 16), (14, 22, 2, 16), (26, 34, 2, 16)]);

    // Text that fits is not touched.
    s.text = "AA".to_owned();
    assert_eq!(size(&e.render(&s)), (24, 20));
}

#[test]
fn a_height_limit_keeps_the_lines_that_fit_when_ellipsizing() {
    let mut e = engine("height");
    // Three paragraphs of 20 px; a height of 45 px fits two lines.
    let mut s = spec("A\nA\nA");
    s.max_width = Some(100.0);
    s.max_height = Some(45.0);
    s.ellipsize = true;
    assert_eq!(size(&e.render(&s)).1, 40);
    // Without ellipsis the height is ignored.
    s.ellipsize = false;
    assert_eq!(size(&e.render(&s)), (12, 60));
    // At least one line stays.
    s.ellipsize = true;
    s.max_height = Some(1.0);
    assert_eq!(size(&e.render(&s)).1, 20);
}

#[test]
fn markup_hides_its_tags_and_invalid_markup_is_shown_as_it_is() {
    let mut e = engine("markup");
    let mut s = spec("<b>A</b>");
    s.markup = true;
    assert_eq!(size(&e.render(&s)), (12, 20), "one glyph");
    s.text = "<b>A&amp;B</b>".to_owned();
    assert_eq!(size(&e.render(&s)), (36, 20), "A, & and B");
    // An unclosed tag is no markup: all four characters are drawn.
    s.text = "<b>A".to_owned();
    assert_eq!(size(&e.render(&s)), (48, 20));
    // render_text takes its text as it is.
    s.markup = false;
    s.text = "<b>A</b>".to_owned();
    assert_eq!(size(&e.render(&s)), (96, 20));
}

#[test]
fn font_descriptions_find_the_family_and_fall_back_to_what_is_installed() {
    let mut e = engine("families");
    let reference = e.render(&spec("A"));
    // A pango font description (style words and a size come off the end) and a plain family list.
    for (font, family_list) in [
        ("Overlay Test Sans Bold Italic 12", false),
        ("Overlay Test Sans 9", false),
        ("No Such Family 12", false),
        ("Sans Serif", false),
        ("Overlay Test Sans, monospace", true),
        ("No Such Family, Overlay Test Sans", true),
        ("No Such Family", true),
        ("Sans", true),
    ] {
        let mut s = spec("A");
        s.family_list = family_list;
        s.font = font.to_owned();
        let asset = e.render(&s);
        assert_eq!(size(&asset), (12, 20), "{font}");
        assert_eq!(asset.pixels, reference.pixels, "{font}");
    }
}

#[test]
fn fonts_are_looked_up_by_character() {
    let e = engine("glyphs");
    assert!(e.has_all_glyphs(overlays_support::FAMILY, "[!] [ok] hello"));
    assert!(e.has_all_glyphs("Sans", ""));
    // Private use characters (the icon fonts' glyphs) are in no installed font.
    assert!(!e.has_all_glyphs(overlays_support::FAMILY, "\u{f071}"));
    assert!(!e.has_all_glyphs(overlays_support::FAMILY, "ok \u{ea74}"));
}

#[test]
fn a_text_without_fonts_is_empty() {
    let mut e = TextEngine::new(&FontSource::Dirs(vec![overlays_support::empty_font_dir(
        &scratch("none"),
    )]));
    let asset = e.render(&spec("A"));
    assert_eq!(size(&asset), (0, 0));
    assert!(!e.has_all_glyphs("Sans", "A"));
}

#[test]
fn the_gatherer_renders_text_on_its_worker_and_wakes_the_waiter() {
    let gatherer =
        AsyncResourceGatherer::with_fonts(FontSource::Dirs(vec![overlays_support::font_dir(
            &scratch("gatherer"),
        )]));
    let resource = Arc::new(TextResource::new(TextResourceData {
        text: "AB".to_owned(),
        font: overlays_support::FAMILY.to_owned(),
        font_size: 15,
        ..TextResourceData::default()
    }));

    let worker: Arc<Mutex<Option<ThreadId>>> = Arc::default();
    let fired = Arc::new(AtomicUsize::new(0));
    {
        let (worker, fired) = (worker.clone(), fired.clone());
        resource.core().listen_finished(Arc::new(move || {
            *worker.lock().unwrap() = Some(std::thread::current().id());
            fired.fetch_add(1, Ordering::SeqCst);
        }));
    }

    gatherer.enqueue(resource.clone());
    gatherer.await_resource(resource.clone());

    assert!(resource.ready());
    let asset = resource.asset().expect("a rendered text");
    assert_eq!(size(&asset), (24, 20));
    assert_ink(&asset, &[(2, 10, 2, 16), (14, 22, 2, 16)]);
    // `finished` fired once, on the worker thread, which is not this one.
    assert_eq!(fired.load(Ordering::SeqCst), 1);
    assert_ne!(
        worker.lock().unwrap().expect("the callback ran"),
        std::thread::current().id()
    );

    // The shared engine draws on the calling thread with the same fonts (render_text).
    let direct = gatherer.text().render(
        &TextResourceData {
            text: "AB".to_owned(),
            font: overlays_support::FAMILY.to_owned(),
            font_size: 15,
            ..TextResourceData::default()
        }
        .spec(),
    );
    assert_eq!(direct.pixels, asset.pixels);
}

#[test]
fn the_gatherer_serves_many_resources_in_order() {
    let gatherer =
        AsyncResourceGatherer::with_fonts(FontSource::Dirs(vec![overlays_support::font_dir(
            &scratch("many"),
        )]));
    let resources: Vec<_> = (1..=8)
        .map(|n| {
            Arc::new(TextResource::new(TextResourceData {
                text: "A".repeat(n),
                font: overlays_support::FAMILY.to_owned(),
                font_size: 15,
                ..TextResourceData::default()
            }))
        })
        .collect();
    for r in &resources {
        gatherer.enqueue(r.clone());
    }
    for (i, r) in resources.iter().enumerate() {
        gatherer.await_resource(r.clone());
        assert_eq!(
            size(&r.asset().expect("rendered")),
            (12 * (i as u32 + 1), 20)
        );
    }
}

/// A resource that panics while it renders.
struct Panicking {
    core: ResourceCore,
}

impl IAsyncResource for Panicking {
    fn render(&self, _env: &WorkerEnv<'_>) {
        panic!("a resource that cannot be rendered");
    }

    fn core(&self) -> &ResourceCore {
        &self.core
    }
}

#[test]
fn a_resource_that_panics_finishes_without_an_asset_and_the_worker_goes_on() {
    let gatherer =
        AsyncResourceGatherer::with_fonts(FontSource::Dirs(vec![overlays_support::font_dir(
            &scratch("panic"),
        )]));
    let bad = Arc::new(Panicking {
        core: ResourceCore::default(),
    });
    gatherer.enqueue(bad.clone());
    gatherer.await_resource(bad.clone());
    assert!(bad.ready());
    assert!(bad.asset().is_none());

    let good = Arc::new(TextResource::new(TextResourceData {
        text: "A".to_owned(),
        font: overlays_support::FAMILY.to_owned(),
        ..TextResourceData::default()
    }));
    gatherer.enqueue(good.clone());
    gatherer.await_resource(good.clone());
    assert!(good.asset().is_some());
}

#[test]
fn images_decode_to_premultiplied_blue_green_red_alpha() {
    let dir = scratch("images");
    let gatherer = AsyncResourceGatherer::with_fonts(FontSource::Dirs(vec![
        overlays_support::empty_font_dir(&dir),
    ]));

    // A 2 x 2 PNG: opaque red, half transparent red, opaque blue, clear.
    let png = overlays_support::png(
        2,
        2,
        &[255, 0, 0, 255, 255, 0, 0, 128, 0, 0, 255, 255, 0, 0, 0, 0],
    );
    let path = dir.join("image.png");
    std::fs::write(&path, &png).expect("the image");

    let resource = Arc::new(ImageResource::new(&path.display().to_string()));
    gatherer.enqueue(resource.clone());
    gatherer.await_resource(resource.clone());
    let asset = resource.asset().expect("a decoded PNG");
    assert_eq!(size(&asset), (2, 2));
    assert_eq!(asset.stride, 8);
    assert_eq!(px(&asset, 0, 0), [0, 0, 255, 255]);
    // 255 * 128 / 255 = 128 premultiplied.
    assert_eq!(px(&asset, 1, 0), [0, 0, 128, 128]);
    assert_eq!(px(&asset, 0, 1), [255, 0, 0, 255]);
    assert_eq!(px(&asset, 1, 1), [0, 0, 0, 0]);

    // Encoded bytes, as the second constructor takes them.
    let resource = Arc::new(ImageResource::from_data(png, None));
    gatherer.enqueue(resource.clone());
    gatherer.await_resource(resource.clone());
    assert_eq!(resource.asset().expect("decoded").pixels, asset.pixels);

    // An SVG fitted into a size.
    let resource = Arc::new(ImageResource::from_svg(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"2\" height=\"2\"><rect width=\"2\" height=\"2\" fill=\"#00ff00\"/></svg>",
        (4, 4),
    ));
    gatherer.enqueue(resource.clone());
    gatherer.await_resource(resource.clone());
    let svg = resource.asset().expect("a rendered SVG");
    assert_eq!(size(&svg), (4, 4));
    assert_eq!(px(&svg, 1, 1), [0, 255, 0, 255]);
}

#[test]
fn an_image_that_does_not_decode_is_ready_without_an_asset() {
    let dir = scratch("broken");
    let gatherer = AsyncResourceGatherer::with_fonts(FontSource::Dirs(vec![
        overlays_support::empty_font_dir(&dir),
    ]));
    std::fs::write(dir.join("broken.png"), b"not an image").expect("the file");

    for path in [dir.join("broken.png"), dir.join("missing.png")] {
        let resource = Arc::new(ImageResource::new(&path.display().to_string()));
        gatherer.enqueue(resource.clone());
        gatherer.await_resource(resource.clone());
        assert!(resource.ready(), "{}", path.display());
        assert!(resource.asset().is_none(), "{}", path.display());
    }
}

#[test]
fn dropping_the_gatherer_joins_its_worker_and_lets_waiters_go() {
    let shared = TextEngineShared::new(FontSource::Dirs(vec![overlays_support::font_dir(
        &scratch("drop"),
    )]));
    shared.warm_up();
    assert!(shared.has_all_glyphs(overlays_support::FAMILY, "A"));

    let gatherer =
        AsyncResourceGatherer::with_fonts(FontSource::Dirs(vec![overlays_support::font_dir(
            &scratch("drop2"),
        )]));
    let resource = Arc::new(TextResource::new(TextResourceData::default()));
    gatherer.enqueue(resource.clone());
    gatherer.await_resource(resource);
    drop(gatherer);
}
