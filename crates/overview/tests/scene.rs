// HyperWM: tests of the overview scene (scene::build). Part of hyperwm-overview, Apache-2.0: see
// LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-scene; docs/OVERVIEW.md section 14. The carousel's scene tests (the
// backdrop, the tiles with their wallpaper, miniatures, chips, borders and buttons, the add-desk buttons, the scrim and
// the carried copy over the tiles, the empty text) are removed with it (section 14); the scene of section 13 gets its
// own tests here, on states set by hand (support::fixed) with every expected place worked out in the comments: the
// chips, buttons, Clear all, the scrim and the carried copy keep hyper-shell's items (desk_tile.rs, recents_window.rs
// at commit fd0c645), the rest is section 13.

mod support;

use hyperwm_overview::covers::CoverPose;
use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::overview::{Flight, MenuLevel, Overview, Phase};
use hyperwm_overview::overviews::Overviews;
use hyperwm_overview::rows;
use hyperwm_overview::scene::build::{SceneContext, build, initial};
use hyperwm_overview::scene::chrome::{ChromeTarget, clear_all_size};
use hyperwm_overview::scene::icon::symbols;
use hyperwm_overview::scene::text::{FontWeight, TextStyle};
use hyperwm_overview::scene::theme::{Color, Role, Theme, tint};
use hyperwm_overview::scene::{Clip, Flat, Group, Primitive, RoundedRect, Scene, Transform};

use support::{AREA, fixed};

#[test]
fn the_letter_tile_takes_the_first_character_upper_cased() {
    assert_eq!(initial("org.example.App"), "O");
    assert_eq!(initial("élan"), "É");
    assert_eq!(initial("ß"), "SS");
    assert_eq!(initial(""), "");
}

#[test]
fn the_scene_exists_while_the_overview_shows() {
    let theme = support::theme();
    let cx = SceneContext {
        theme: &theme,
        text: &support::FixedText,
        apps: &support::NoApps,
    };
    let mut overviews = Overviews::new();
    // Adapted by the architect of the fleet Overview 2: an overview of the fixture's profile instead of the carousel's
    // fixture.
    let mut closed = Overview::new(support::SCREEN);
    closed.profile = support::profile();
    closed.open = false;
    closed.phase = Phase::Closed;
    overviews.outputs.insert(support::SCREEN.to_owned(), closed);
    assert!(overviews.scene(support::SCREEN, &cx).is_none());
    assert!(overviews.scene("DP-9", &cx).is_none());
    overviews
        .outputs
        .get_mut(support::SCREEN)
        .expect("the output")
        .phase = Phase::Closing;
    let scene = overviews
        .scene(support::SCREEN, &cx)
        .expect("shown while closing");
    assert_eq!(scene.work_area, AREA);
}

/// The fixture's theme: role i is the grey (i + 1)/18, opaque.
fn color(role: Role) -> Color {
    support::theme().color(role)
}

/// The work area's origin: the content group's translation.
fn content() -> Transform {
    Transform::translate(AREA.x, AREA.y)
}

/// A face of 300 × 200: a 600 × 400 window fitted (half its size), so a 16 px rounding is 8 on the face.
fn face() -> Size {
    Size::new(300.0, 200.0)
}

/// Two desks. Desk "workspace:1" (row 0, in the middle, no transform, the band (100, 50, 1000, 450)) has the windows
/// `a`, `b`, `c` (600 × 400 each) as covers at the offsets −1, 0, 1 (its scroll at 1): `a` under translate(155, 200),
/// `b` (selected) under translate(455, 150), `c` under translate(755, 200). Desk "workspace:2" (row 1, above, empty)
/// is under translate(100, 10) · scale(0.5) with the same band and dimmed by 0.5.
fn overview() -> Overview {
    let windows = ["a", "b", "c"]
        .iter()
        .map(|address| fixed::window(address, 1, 600.0, 400.0))
        .collect();
    let desk = fixed::desk("workspace:1", 1, windows);
    let band = Rect::new(100.0, 50.0, 1000.0, 450.0);
    let covers = vec![
        fixed::cover("a", 0, face(), Transform::translate(155.0, 200.0)),
        fixed::cover("b", 1, face(), Transform::translate(455.0, 150.0)),
        fixed::cover("c", 2, face(), Transform::translate(755.0, 200.0)),
    ];
    let middle = fixed::row(
        0,
        desk,
        covers,
        1.0,
        fixed::place(0.0, Transform::IDENTITY, 0.0, band),
    );
    let above_transform = Transform::translate(100.0, 10.0).then(Transform::scale(0.5, 0.5));
    let above = fixed::row(
        1,
        fixed::desk("workspace:2", 2, Vec::new()),
        Vec::new(),
        0.0,
        fixed::place(1.0, above_transform, 0.5, band),
    );
    let mut overview = fixed::overview(vec![middle, above], 0, "b");
    overview.clear_all_size = clear_all_size(&support::FixedText, &overview.profile);
    overview
}

fn scene_of(overview: &Overview) -> Scene {
    let theme: Theme = support::theme();
    let cx = SceneContext {
        theme: &theme,
        text: &support::FixedText,
        apps: &support::NoApps,
    };
    build(overview, &cx)
}

fn fill_of(flat: &Flat) -> Option<(RoundedRect, Color)> {
    match flat.primitive {
        Primitive::Fill { shape, color } => Some((*shape, *color)),
        _ => None,
    }
}

fn window_of<'a>(flat: &Flat<'a>) -> Option<&'a str> {
    match flat.primitive {
        Primitive::Window { address, .. } => Some(address.as_str()),
        _ => None,
    }
}

fn text_of<'a>(flat: &Flat<'a>) -> Option<&'a str> {
    match flat.primitive {
        Primitive::Text(run) => Some(run.text.as_str()),
        _ => None,
    }
}

/// The index in `flats` of the first text run `text`.
fn text_index(flats: &[Flat], text: &str) -> usize {
    flats
        .iter()
        .position(|flat| text_of(flat) == Some(text))
        .unwrap_or_else(|| panic!("no text {text:?}"))
}

fn style(pixel_size: f64, weight: FontWeight) -> TextStyle {
    TextStyle { pixel_size, weight }
}

#[test]
fn the_overview_draws_no_background_of_its_own_only_the_dimming() {
    let overview = overview();
    let scene = scene_of(&overview);
    assert_eq!(scene.work_area, AREA);
    // The content item: the work area's origin at the content's opacity; nothing before it.
    assert_eq!(
        scene.primitives[0],
        Primitive::PushGroup(Group {
            transform: content(),
            opacity: 1.0,
            clip: None,
        })
    );
    // The first thing drawn is the dimming: the work area (the cutout's radius, min(10, floor(689 / 2)) = 10) in the
    // theme's scrim (role 15 of 17: grey 15/18) at 40 % once the overview is in (section 13.2 item 9).
    let level = 15.0 / 18.0;
    assert_eq!(
        scene.primitives[1],
        Primitive::Fill {
            shape: RoundedRect::new(Rect::new(0.0, 0.0, 1210.0, 689.0), 10.0),
            color: Color::new(level, level, level, 0.4),
        }
    );
    // No backdrop: nothing covers the work area opaquely, and the only pictures are the three windows' buffers.
    let flats = scene.flatten();
    let view = Rect::new(0.0, 0.0, 1210.0, 689.0);
    for flat in &flats {
        if let Some((shape, color)) = fill_of(flat) {
            assert!(
                !(shape.rect == view && color.a >= 1.0),
                "an opaque background {flat:?}"
            );
        }
        assert!(!matches!(flat.primitive, Primitive::Image { .. }));
    }
    let windows: Vec<&str> = flats.iter().filter_map(window_of).collect();
    assert_eq!(windows.len(), 3);
    // Balanced groups.
    let pushes = scene
        .primitives
        .iter()
        .filter(|p| matches!(p, Primitive::PushGroup(_)))
        .count();
    let pops = scene
        .primitives
        .iter()
        .filter(|p| matches!(p, Primitive::PopGroup))
        .count();
    assert_eq!(pushes, pops);
}

#[test]
fn the_dimming_comes_with_the_progress_and_the_content_fades_as_a_whole() {
    let mut overview = overview();
    let level = 15.0 / 18.0;
    // Half way: 0.4 × 0.5 = 0.2.
    overview.progress = 0.5;
    assert_eq!(
        scene_of(&overview).primitives[1],
        Primitive::Fill {
            shape: RoundedRect::new(Rect::new(0.0, 0.0, 1210.0, 689.0), 10.0),
            color: Color::new(level, level, level, 0.2),
        }
    );
    // At the desk no dimming is drawn at all.
    overview.progress = 0.0;
    let scene = scene_of(&overview);
    assert!(
        !matches!(scene.primitives[1], Primitive::Fill { shape, .. } if shape.rect.width == 1210.0)
    );
    // Going home the whole content fades: every primitive's opacity is halved with content_opacity 0.5.
    overview.progress = 1.0;
    overview.content_opacity = 0.5;
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    let b = flats
        .iter()
        .find(|flat| window_of(flat) == Some("b"))
        .expect("b's window");
    assert_eq!(b.opacity, 0.5);
}

#[test]
fn rows_are_drawn_from_the_outermost_to_the_middle_lowered_by_their_dim() {
    let overview = overview();
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    // The row above (offset 1) before the middle one (offset 0): its label before the middle row's and its covers.
    let above = text_index(&flats, "Desktop 2");
    let middle = text_index(&flats, "Desktop 1");
    let first_window = flats
        .iter()
        .position(|flat| window_of(flat).is_some())
        .expect("windows");
    assert!(above < first_window && first_window < middle);
    // The row above at 1 − 0.5 of its opacity, under its transform after the content's.
    assert_eq!(flats[above].opacity, 0.5);
    assert_eq!(
        flats[above].transform,
        content().then(Transform::translate(100.0, 10.0).then(Transform::scale(0.5, 0.5)))
    );
    assert_eq!(flats[middle].opacity, 1.0);
    assert_eq!(flats[middle].transform, content());
    // The middle row's chip at its band's top-left (100, 50): 24 + 8 + 86 + 20 = 138 dp wide in its room (1000 − 24 −
    // 8), 36 dp high, with the windows' rounding (16, at most half its height), surfaceContainerHighest at 0.94.
    let chip = flats
        .iter()
        .filter(|flat| flat.transform == content())
        .find_map(|flat| {
            fill_of(flat).filter(|(shape, _)| shape.rect == Rect::new(100.0, 50.0, 138.0, 36.0))
        })
        .expect("the middle row's chip");
    assert_eq!(chip.0.radius, 16.0);
    assert_eq!(
        chip.1,
        color(Role::SurfaceContainerHighest).with_alpha(0.94)
    );
    // Its label 40 dp from its start, centred on it (centred(36, 17.5) = round(18 − 9.25) = 9), elided at 86 dp, the
    // shell's 14 sp MEDIUM in onSurface.
    let Primitive::Text(run) = flats[middle].primitive else {
        panic!("a text");
    };
    assert_eq!(run.origin, Point::new(140.0, 59.0));
    assert_eq!(run.max_width, Some(86.0));
    assert_eq!(run.style, style(14.0, FontWeight::Medium));
    assert_eq!(run.color, color(Role::OnSurface));
    // The dismiss button 8 dp after the chip, level with it: (246, 50), 36 dp on the primary colour with a 27 dp
    // close icon centred in it (centred(36, 27)) in onPrimary.
    let dismiss = flats
        .iter()
        .filter(|flat| flat.transform == content())
        .find_map(|flat| {
            fill_of(flat).filter(|(shape, _)| shape.rect == Rect::new(246.0, 50.0, 36.0, 36.0))
        })
        .expect("the middle row's dismiss button");
    assert_eq!(
        dismiss,
        (
            RoundedRect::new(Rect::new(246.0, 50.0, 36.0, 36.0), 18.0),
            color(Role::Primary)
        )
    );
    assert!(flats.iter().any(|flat| flat.transform == content()
        && flat.primitive
            == &Primitive::Symbol {
                name: symbols::CLOSE,
                rect: Rect::new(250.0, 54.0, 27.0, 27.0),
                size: 27.0,
                color: color(Role::OnPrimary),
            }));
    // A committed row shows no dismiss button.
    let mut committed = overview.clone();
    committed.rows[0].committed = true;
    let scene = scene_of(&committed);
    assert!(!scene.flatten().iter().any(|flat| {
        flat.transform == content()
            && fill_of(flat)
                .is_some_and(|(shape, _)| shape.rect == Rect::new(246.0, 50.0, 36.0, 36.0))
    }));
}

#[test]
fn covers_are_groups_in_depth_order_with_rounding_and_shadow() {
    let overview = overview();
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    // Offsets −1, 0, 1: the outer two first (in their order), the middle one last.
    let windows: Vec<(usize, &str)> = flats
        .iter()
        .enumerate()
        .filter_map(|(index, flat)| window_of(flat).map(|address| (index, address)))
        .collect();
    assert_eq!(
        windows
            .iter()
            .map(|(_, address)| *address)
            .collect::<Vec<_>>(),
        ["a", "c", "b"]
    );
    let face_rect = Rect::new(0.0, 0.0, 300.0, 200.0);
    for ((index, address), translation) in
        windows
            .iter()
            .zip([(155.0, 200.0), (755.0, 200.0), (455.0, 150.0)])
    {
        let flat = &flats[*index];
        let transform = content().then(Transform::translate(translation.0, translation.1));
        assert_eq!(flat.transform, transform, "{address}'s transform");
        assert_eq!(
            flat.primitive,
            &Primitive::Window {
                address: (*address).to_owned(),
                dest: face_rect,
            }
        );
        // Clipped to its face with a 16 px rounding scaled with the face: 16 × 300 / 600 = 8.
        assert_eq!(
            flat.clips,
            vec![Clip {
                shape: RoundedRect::new(face_rect, 8.0),
                transform,
            }]
        );
        // The theme's shadow just before it, unclipped: 6 dp down, 16 dp of blur, the shadow role (14 of 17) at 0.3.
        let shadow = &flats[index - 1];
        let level = 14.0 / 18.0;
        assert_eq!(
            shadow.primitive,
            &Primitive::Shadow {
                shape: RoundedRect::new(face_rect, 8.0),
                offset: Point::new(0.0, 6.0),
                blur: 16.0,
                spread: 0.0,
                color: Color::new(level, level, level, 0.3),
            }
        );
        assert_eq!(shadow.transform, transform);
        assert!(shadow.clips.is_empty());
    }
    // A cover that is not visible (past the edge, carried, hidden) is not drawn.
    let mut hidden = overview.clone();
    hidden.rows[0].covers[2].visible = false;
    let scene = scene_of(&hidden);
    assert_eq!(
        scene
            .flatten()
            .iter()
            .filter_map(window_of)
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    // A turned cover keeps its projective transform: the group is the cover's matrix, not a bounding box.
    let turned = Transform::new([[1.0, 0.0, 300.0], [0.12, 1.0, 176.0], [0.0004, 0.0, 0.92]]);
    let mut perspective = overview.clone();
    perspective.rows[0].covers[0].transform = turned;
    let scene = scene_of(&perspective);
    let flats = scene.flatten();
    let a = flats
        .iter()
        .find(|flat| window_of(flat) == Some("a"))
        .expect("a's window");
    assert_eq!(a.transform, content().then(turned));
    assert_eq!(a.clips[0].output_rect(), None);
}

#[test]
fn only_the_selected_cover_has_the_window_chip_and_the_close_button() {
    let overview = overview();
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    let on_b = content().then(Transform::translate(455.0, 150.0));
    // One window chip, the app's name (the class without a desktop entry), on b's face.
    let names: Vec<&Flat> = flats
        .iter()
        .filter(|flat| text_of(flat) == Some("org.example.App"))
        .collect();
    assert_eq!(names.len(), 1);
    assert_eq!(names[0].transform, on_b);
    // The chip (8, 8), 138 dp wide in its room (240 − 16 = 224: from 8 dp to 8 dp before the close button), the label
    // at (8 + 40, 8 + 9).
    let Primitive::Text(run) = names[0].primitive else {
        panic!("a text");
    };
    assert_eq!(run.origin, Point::new(48.0, 17.0));
    assert_eq!(run.max_width, Some(86.0));
    assert!(flats.iter().any(|flat| flat.transform == on_b
        && fill_of(flat)
            == Some((
                RoundedRect::new(Rect::new(8.0, 8.0, 138.0, 36.0), 16.0),
                color(Role::SurfaceContainerHighest).with_alpha(0.94)
            ))));
    // No icon in the theme: the letter tile, 24 dp at (16, 8 + centred(36, 24) = 14), corners 0.28 of it, the
    // tertiary container, and the first letter.
    assert!(flats.iter().any(|flat| flat.transform == on_b
        && fill_of(flat)
            == Some((
                RoundedRect::new(Rect::new(16.0, 14.0, 24.0, 24.0), 24.0 * 0.28),
                color(Role::TertiaryContainer)
            ))));
    assert!(
        flats
            .iter()
            .any(|flat| flat.transform == on_b && text_of(flat) == Some("O"))
    );
    // The close button, 36 dp, at the face's top-right: 300 − 36 − 8 = 256 across, 8 down (level with the chip).
    assert!(flats.iter().any(|flat| flat.transform == on_b
        && fill_of(flat)
            == Some((
                RoundedRect::new(Rect::new(256.0, 8.0, 36.0, 36.0), 18.0),
                color(Role::Primary)
            ))));
    // The side covers carry no chrome: nothing but their shadow and their window under their transforms.
    for translation in [(155.0, 200.0), (755.0, 200.0)] {
        let side = content().then(Transform::translate(translation.0, translation.1));
        let kinds: Vec<&Primitive> = flats
            .iter()
            .filter(|flat| flat.transform == side)
            .map(|flat| flat.primitive)
            .collect();
        assert_eq!(kinds.len(), 2);
        assert!(matches!(kinds[0], Primitive::Shadow { .. }));
        assert!(matches!(kinds[1], Primitive::Window { .. }));
    }
    // The chip and the close button come in with the chrome: none while it is 0, at its opacity in between.
    let mut fading = overview.clone();
    fading.chrome = 0.0;
    let scene = scene_of(&fading);
    assert!(
        !scene
            .flatten()
            .iter()
            .any(|flat| text_of(flat) == Some("org.example.App"))
    );
    fading.chrome = 0.25;
    let scene = scene_of(&fading);
    let flats = scene.flatten();
    let name = flats
        .iter()
        .find(|flat| text_of(flat) == Some("org.example.App"))
        .expect("the chip's label");
    assert_eq!(name.opacity, 0.25);
    // Hovered: the chip tinted by onSurface at 0.08, the close button by onPrimary at 0.12.
    let mut hovered = overview.clone();
    hovered.hover.targets = vec![
        ChromeTarget::WindowChip {
            row: 0,
            address: "b".to_owned(),
        },
        ChromeTarget::CloseWindow {
            row: 0,
            address: "b".to_owned(),
        },
    ];
    let scene = scene_of(&hovered);
    let flats = scene.flatten();
    let chip = tint(
        color(Role::SurfaceContainerHighest).with_alpha(0.94),
        color(Role::OnSurface).with_alpha(0.08),
    );
    assert!(flats.iter().any(|flat| flat.transform == on_b
        && fill_of(flat)
            == Some((
                RoundedRect::new(Rect::new(8.0, 8.0, 138.0, 36.0), 16.0),
                chip
            ))));
    let close = tint(
        color(Role::Primary),
        color(Role::OnPrimary).with_alpha(0.12),
    );
    assert!(flats.iter().any(|flat| flat.transform == on_b
        && fill_of(flat)
            == Some((
                RoundedRect::new(Rect::new(256.0, 8.0, 36.0, 36.0), 18.0),
                close
            ))));
}

#[test]
fn an_empty_desk_shows_its_icon_and_the_add_desk_row_its_plus() {
    let mut overview = overview();
    overview.right_desk_id = 3;
    overview.add_alpha = 0.5;
    // The add-desk row is index −1, one row below the middle one (the rows' scroll at 0): rows::row_place(−1, ..), the
    // contract's place of a row (section 14.4.3), as the machine keeps it in `add_row` while the overview is in.
    let place = rows::row_place(-1.0, Size::new(AREA.width, AREA.height), 1.0);
    overview.add_row = Some(place);
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    let above = content().then(Transform::translate(100.0, 10.0).then(Transform::scale(0.5, 0.5)));
    // The empty desk's icon in its band's middle: min(48 dp, min(1000, 450) × 0.25) = 48, at (100 + 500 − 24,
    // 50 + 225 − 24) = (576, 251), onSurface at 0.6 (the decorations at progress 1), in the row dimmed to 0.5.
    let icon = flats
        .iter()
        .find(|flat| {
            flat.transform == above
                && matches!(flat.primitive, Primitive::Symbol { rect, .. } if *rect == Rect::new(576.0, 251.0, 48.0, 48.0))
        })
        .expect("the empty desk's icon");
    assert_eq!(
        icon.primitive,
        &Primitive::Symbol {
            name: symbols::DESKTOP_WINDOWS,
            rect: Rect::new(576.0, 251.0, 48.0, 48.0),
            size: 48.0,
            color: color(Role::OnSurface).with_alpha(0.6),
        }
    );
    assert_eq!(icon.opacity, 0.5);
    // The add-desk row's "+" in its band's middle, at the chrome times add_alpha (0.5), in the row lowered by its dim
    // (rows::NEIGHBOUR_DIM at one row away: 0.5).
    let transform = content().then(place.transform);
    let plus = flats
        .iter()
        .find(|flat| {
            flat.transform == transform
                && matches!(flat.primitive, Primitive::Symbol { name, .. } if *name == symbols::ADD)
        })
        .expect("the add-desk row's plus");
    let size = 48.0_f64.min(place.band.width.min(place.band.height) * 0.25);
    let Primitive::Symbol { rect, .. } = plus.primitive else {
        panic!("a symbol");
    };
    assert_eq!(rect.width, size);
    assert!((rect.x + size / 2.0 - place.band.center().x).abs() <= 1.0);
    assert!((rect.y + size / 2.0 - place.band.center().y).abs() <= 1.0);
    assert!((plus.opacity - 0.5 * (1.0 - rows::NEIGHBOUR_DIM)).abs() < 1e-12);
    // A pending desk's empty row shows "+" instead.
    let mut pending = overview.clone();
    pending.rows[1].desk.desk.pending = true;
    let scene = scene_of(&pending);
    assert!(scene.flatten().iter().any(|flat| flat.transform == above
        && matches!(flat.primitive, Primitive::Symbol { name, rect, .. } if *name == symbols::ADD && *rect == Rect::new(576.0, 251.0, 48.0, 48.0))));
    // Without a number for a new desk there is no add-desk row.
    overview.right_desk_id = 0;
    let scene = scene_of(&overview);
    assert!(
        !scene
            .flatten()
            .iter()
            .any(|flat| flat.transform == transform)
    );
}

#[test]
fn clear_all_stands_at_the_work_area_s_top_right() {
    let mut overview = overview();
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    // (63 + 48) × 40 dp, 12 dp from the top and the right edge: (1210 − 12 − 111, 12) = (1087, 12); the windows'
    // rounding (16) for corners, at most half its height; secondaryContainer; the label centred (centred(111, 63) = 56 − 32 = 24, centred(40, 17.5) = round(10.75)
    // = 11) in onSecondaryContainer.
    let rect = Rect::new(1087.0, 12.0, 111.0, 40.0);
    assert_eq!(overview.clear_all_rect(), rect);
    assert!(flats.iter().any(|flat| flat.transform == content()
        && fill_of(flat)
            == Some((
                RoundedRect::new(rect, 16.0),
                color(Role::SecondaryContainer)
            ))));
    let label = text_index(&flats, "Clear all");
    let Primitive::Text(run) = flats[label].primitive else {
        panic!("a text");
    };
    assert_eq!(run.origin, Point::new(1111.0, 23.0));
    assert_eq!(run.color, color(Role::OnSecondaryContainer));
    // It fades in with the chrome and is tinted when hovered.
    overview.chrome = 0.5;
    overview.hover.targets = vec![ChromeTarget::ClearAll];
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    let hovered = tint(
        color(Role::SecondaryContainer),
        color(Role::OnSecondaryContainer).with_alpha(0.08),
    );
    let fill = flats
        .iter()
        .find(|flat| fill_of(flat) == Some((RoundedRect::new(rect, 16.0), hovered)))
        .expect("the hovered button");
    assert_eq!(fill.opacity, 0.5);
    overview.chrome = 0.0;
    let scene = scene_of(&overview);
    assert!(
        !scene
            .flatten()
            .iter()
            .any(|flat| text_of(flat) == Some("Clear all"))
    );
}

#[test]
fn without_desks_the_empty_text_shows_and_no_buttons() {
    let mut overview = overview();
    overview.rows.clear();
    overview.desks.clear();
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    // "No recent items" centred: 15 characters × 8 = 120 wide, 20 high at 16 px; centred(1210, 120) = 605 − 60 = 545,
    // centred(689, 20) = 345 − 10 = 335 (an odd length centres at (length + 1) / 2).
    let texts: Vec<&Flat> = flats
        .iter()
        .filter(|flat| text_of(flat).is_some())
        .collect();
    assert_eq!(texts.len(), 1);
    let Primitive::Text(run) = texts[0].primitive else {
        panic!("a text");
    };
    assert_eq!(run.text, "No recent items");
    assert_eq!(run.origin, Point::new(545.0, 335.0));
    assert_eq!(run.style, style(16.0, FontWeight::Normal));
    assert_eq!(run.color, color(Role::OnSurfaceVariant));
    assert!(
        !flats
            .iter()
            .any(|flat| matches!(flat.primitive, Primitive::Symbol { .. }))
    );
}

#[test]
fn the_menu_slides_out_of_the_window_chip() {
    let mut overview = overview();
    overview.menu.address = "b".to_owned();
    overview.menu.row = "workspace:1".to_owned();
    overview.menu.level = MenuLevel::Main;
    overview.menu.slide = 0.5;
    overview.menu.keyboard = true;
    overview.menu.focus = 0;
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    // b's chip's bottom-left (8, 44) is at (463, 194) in the view; the panel 4 dp below at (463, 198), 224 dp wide,
    // 8 + 3 × 40 + 8 = 136 high, cut to half of it by the slide: 68; its corners the windows' rounding (16), at most
    // half of that height (34): 16.
    let panel = Rect::new(463.0, 198.0, 224.0, 68.0);
    let label = text_index(&flats, "Move to desktop");
    let menu = &flats[label];
    assert_eq!(menu.transform, content());
    assert_eq!(
        menu.clips.iter().map(|clip| clip.shape).collect::<Vec<_>>(),
        [RoundedRect::new(panel, 16.0)]
    );
    // Over every row and cover: after b's window.
    let b = flats
        .iter()
        .position(|flat| window_of(flat) == Some("b"))
        .expect("b's window");
    assert!(b < label);
    // The panel in surfaceContainer, the keyboard's entry (463, 206, 224, 40) under onSurface at 0.12.
    assert!(flats.iter().any(|flat| fill_of(flat)
        == Some((RoundedRect::new(panel, 16.0), color(Role::SurfaceContainer)))));
    assert!(flats.iter().any(|flat| fill_of(flat)
        == Some((
            RoundedRect::new(Rect::new(463.0, 206.0, 224.0, 40.0), 0.0),
            color(Role::OnSurface).with_alpha(0.12)
        ))));
    // The label 12 dp in, centred on the entry (centred(40, 17.5) = 11), elided before the arrow (224 − 24 − 24 − 12);
    // the arrow 12 dp before the entry's end: (463 + 224 − 12 − 24, 206 + 8).
    let Primitive::Text(run) = menu.primitive else {
        panic!("a text");
    };
    assert_eq!(run.origin, Point::new(475.0, 217.0));
    assert_eq!(run.max_width, Some(164.0));
    assert_eq!(run.style, style(14.0, FontWeight::Normal));
    assert!(flats.iter().any(|flat| matches!(flat.primitive,
        Primitive::Symbol { name, rect, .. } if *name == symbols::ARROW_FORWARD && *rect == Rect::new(651.0, 214.0, 24.0, 24.0))));
    // The desks' list: the monitor's other desk by its label, no arrow.
    overview.menu.level = MenuLevel::Desks;
    overview.menu.slide = 1.0;
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    let desk = text_index(&flats, "Desktop 2");
    let last = flats
        .iter()
        .rposition(|flat| text_of(flat) == Some("Desktop 2"))
        .expect("the entry");
    assert!(desk < last, "the row's label and the menu's entry");
    assert_eq!(
        flats[last]
            .clips
            .iter()
            .map(|clip| clip.shape)
            .collect::<Vec<_>>(),
        [RoundedRect::new(Rect::new(463.0, 198.0, 224.0, 56.0), 16.0)]
    );
    // Closed: no menu.
    overview.menu.level = MenuLevel::Closed;
    let scene = scene_of(&overview);
    assert!(
        !scene
            .flatten()
            .iter()
            .any(|flat| text_of(flat) == Some("Move to desktop"))
    );
}

#[test]
fn a_carried_window_lifts_over_the_scrim_and_its_drop_row_rises_with_it() {
    let mut overview = overview();
    overview.rows[0].covers[1].visible = false;
    overview.pointer.carried = "b".to_owned();
    overview.pointer.carried_from = 0;
    overview.pointer.position = Point::new(400.0, 300.0);
    overview.pointer.grip = Point::new(50.0, 40.0);
    overview.pointer.carried_size = Size::new(300.0, 200.0);
    overview.pointer.drop_row = Some(1);
    overview.rows[1].drop_target = true;
    overview.lift = 1.0;
    overview.shrink = 0.55;
    overview.scrim = 0.45;
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    // The scrim over the work area at 0.45, after the rows that are not the drop target.
    let level = 15.0 / 18.0;
    let scrim = flats
        .iter()
        .position(|flat| {
            fill_of(flat)
                == Some((
                    RoundedRect::new(Rect::new(0.0, 0.0, 1210.0, 689.0), 10.0),
                    Color::new(level, level, level, 0.45),
                ))
        })
        .expect("the scrim");
    let middle = text_index(&flats, "Desktop 1");
    let above = text_index(&flats, "Desktop 2");
    assert!(middle < scrim && scrim < above);
    // The drop target's border: its band grown by 2 + 3 dp, 3 dp wide, the primary colour, the windows' radius + 5.
    assert!(flats.iter().any(|flat| flat.primitive
        == &Primitive::Border {
            shape: RoundedRect::new(Rect::new(95.0, 45.0, 1010.0, 460.0), 21.0),
            width: 3.0,
            color: color(Role::Primary),
        }));
    // The carried copy last: lifted (1.05) and shrunk (0.55) about the grip, which stays at the pointer:
    // translate(400 − 50, 300 − 40) · scale_about((50, 40), 0.5775).
    let copy = flats
        .iter()
        .rposition(|flat| window_of(flat) == Some("b"))
        .expect("the carried window");
    assert!(copy > above);
    let transform = content()
        .then(Transform::translate(350.0, 260.0))
        .then(Transform::scale_about(Point::new(50.0, 40.0), 1.05 * 0.55));
    assert_eq!(flats[copy].transform, transform);
    // The grip at the pointer (output-local: the work area's origin added).
    let grip = flats[copy].transform.map(Point::new(50.0, 40.0));
    assert!((grip.x - (400.0 + AREA.x)).abs() < 1e-9 && (grip.y - (300.0 + AREA.y)).abs() < 1e-9);
    // Its shadow (6 dp down and 16 dp of blur at full lift, the shadow colour at 0.5), its picture on
    // surfaceContainerHigh clipped to min(16, 150, 100) = 16, its 2 dp primary outline.
    let whole = Rect::new(0.0, 0.0, 300.0, 200.0);
    let shadow = Color::new(14.0 / 18.0, 14.0 / 18.0, 14.0 / 18.0, 0.5);
    assert!(flats.iter().any(|flat| flat.transform == transform
        && flat.primitive
            == &Primitive::Shadow {
                shape: RoundedRect::new(whole, 16.0),
                offset: Point::new(0.0, 6.0),
                blur: 16.0,
                spread: 0.0,
                color: shadow,
            }));
    assert_eq!(flats[copy].clips[0].shape, RoundedRect::new(whole, 16.0));
    assert_eq!(
        fill_of(&flats[copy - 1]),
        Some((
            RoundedRect::new(whole, 16.0),
            color(Role::SurfaceContainerHigh)
        ))
    );
    assert_eq!(
        flats[copy + 1].primitive,
        &Primitive::Border {
            shape: RoundedRect::new(whole, 16.0),
            width: 2.0,
            color: color(Role::Primary),
        }
    );
    // Only one picture of b: its cover is hidden while it is carried.
    assert_eq!(
        flats
            .iter()
            .filter(|flat| window_of(flat) == Some("b"))
            .count(),
        1
    );
}

#[test]
fn the_move_flight_draws_the_window_on_its_way() {
    let mut overview = overview();
    overview.rows[0].covers[2].visible = false;
    let flight = Transform::translate(600.0, 100.0).then(Transform::scale(0.5, 0.5));
    overview.flight = Some(Flight {
        address: "c".to_owned(),
        desk: overview.desks[1].clone(),
        from: "workspace:1".to_owned(),
        face: face(),
        from_pose: CoverPose::default(),
        to_pose: CoverPose::default(),
        pose: CoverPose::default(),
        transform: flight,
    });
    overview.copy_fade = 0.6;
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    let c = flats
        .iter()
        .rposition(|flat| window_of(flat).is_some())
        .expect("a window");
    assert_eq!(window_of(&flats[c]), Some("c"));
    assert_eq!(flats[c].transform, content().then(flight));
    assert!((flats[c].opacity - 0.6).abs() < 1e-12);
    // Its face's rounding: 16 × 300 / 600.
    assert_eq!(
        flats[c].clips[0].shape,
        RoundedRect::new(Rect::new(0.0, 0.0, 300.0, 200.0), 8.0)
    );
    // Faded out: not drawn.
    overview.copy_fade = 0.0;
    let scene = scene_of(&overview);
    assert!(
        !scene
            .flatten()
            .iter()
            .any(|flat| window_of(flat) == Some("c"))
    );
}

#[test]
fn the_anchor_row_comes_last_while_its_windows_fly_and_the_others_fade_with_a_launch() {
    let mut overview = overview();
    // The row above is the anchor (its windows fly), the progress a quarter of the way back.
    overview.anchor_key = "workspace:2".to_owned();
    overview.phase = Phase::Launching;
    overview.progress = 0.25;
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    let middle = text_index(&flats, "Desktop 1");
    let above = text_index(&flats, "Desktop 2");
    assert!(middle < above, "the anchor row over the middle one");
    // The other row at the progress (the shell's tiles' fade while launching), the anchor at 1 − its dim.
    let a = flats
        .iter()
        .find(|flat| window_of(flat) == Some("a"))
        .expect("a's window");
    assert_eq!(a.opacity, 0.25);
    assert_eq!(flats[above].opacity, 0.5);
    // Open: by depth again, the middle row last.
    overview.phase = Phase::Open;
    overview.progress = 1.0;
    let scene = scene_of(&overview);
    let flats = scene.flatten();
    assert!(text_index(&flats, "Desktop 2") < text_index(&flats, "Desktop 1"));
}
