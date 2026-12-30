// HyperWM: tests of the navigation card's primitives (scene::card) against hyper-shell's card
// (crates/hyper-shell/src/navigation/navigation_window.rs at commit fd0c645: 56 dp high, at least 72 dp wide and the row
// plus 40 dp, radius half its height, `surfaceContainerHigh`, a max(1, dp(1)) border of `primary` at 0.25, the plain
// shadow 2 dp lower and 1 dp past the bottom in `shadow` at 0.25, the 24 dp icon in `primary` (`surfaceText` at 0.6
// for nothing), 8 dp, the 16 dp MEDIUM label in `surfaceText`; placed by `card_x` and `card_y`, the exit 96 dp
// sideways or 64 dp down, opacity `reach × (1 − exit)`, scaled about its centre). Texts are measured by the fixture's
// fixed advance. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): unit overview-scene; docs/OVERVIEW.md section 12.6. Fleet Overview 2: unit overview2-scene
// keeps it; its architect adapted it to `SceneContext` without `draw_wallpaper` and to the projective `Transform`'s
// `dx()` (docs/OVERVIEW.md section 14).

mod support;

use hypertk_gestures::NavigationOutcome;
use hyperwm_overview::geometry::{Point, Rect};
use hyperwm_overview::overview::Overview;
use hyperwm_overview::overviews::Overviews;
use hyperwm_overview::scene::build::SceneContext;
use hyperwm_overview::scene::text::FontWeight;
use hyperwm_overview::scene::theme::{Color, Role};
use hyperwm_overview::scene::{Group, Primitive, RoundedRect, Transform, flatten};

fn overviews() -> Overviews {
    let mut overviews = Overviews::new();
    let mut overview = Overview::new(support::SCREEN);
    overview.profile = support::profile();
    overviews
        .outputs
        .insert(support::SCREEN.to_owned(), overview);
    let card = &mut overviews.navigation.card;
    card.output = support::SCREEN.to_owned();
    card.shown = true;
    card.target = NavigationOutcome::Recents;
    card.scale = 1.08;
    card.finger_x = 700.0;
    card.up = 10.0;
    card.overview_distance = 300.0;
    card.band = 8.0;
    card.reach = 1.0;
    overviews
}

fn card(overviews: &Overviews) -> Option<Vec<Primitive>> {
    let theme = support::theme();
    overviews.card_scene(
        support::SCREEN,
        &SceneContext {
            theme: &theme,
            text: &support::FixedText,
            apps: &support::NoApps,
        },
    )
}

fn color(role: Role) -> Color {
    support::theme().color(role)
}

#[test]
fn the_card_follows_the_rounding_with_its_icon_and_label() {
    let overviews = overviews();
    let primitives = card(&overviews).expect("the card");
    // "Recent apps": 11 × 8 = 88 wide, 20 high; the row 24 + 8 + 88 = 120 × 24; the card max(72, 160) × 56.
    // x = max(16, min(1280 − 160 − 16, 700 − 80)) = 620; y = 720 − 8 − 56 − 24 − min(10, 300) × 0.6 = 626.
    assert_eq!(
        primitives[0],
        Primitive::PushGroup(Group {
            transform: Transform::translate(620.0, 626.0)
                .then(Transform::scale_about(Point::new(80.0, 28.0), 1.08)),
            opacity: 1.0,
            clip: None,
        })
    );
    assert_eq!(
        primitives[1],
        Primitive::Fill {
            shape: RoundedRect::new(Rect::new(0.0, 2.0, 160.0, 57.0), 16.0),
            color: color(Role::Shadow).with_alpha(0.25),
        }
    );
    assert_eq!(
        primitives[2],
        Primitive::Fill {
            shape: RoundedRect::new(Rect::new(0.0, 0.0, 160.0, 56.0), 16.0),
            color: color(Role::SurfaceContainerHigh),
        }
    );
    assert_eq!(
        primitives[3],
        Primitive::Border {
            shape: RoundedRect::new(Rect::new(0.0, 0.0, 160.0, 56.0), 16.0),
            width: 1.0,
            color: color(Role::Primary).with_alpha(0.25),
        }
    );
    // The row centred: (20, 16); the icon at its start, the label 8 dp after it, centred in the row's 24.
    assert_eq!(
        primitives[4],
        Primitive::Symbol {
            name: "grid_view",
            rect: Rect::new(20.0, 16.0, 24.0, 24.0),
            size: 24.0,
            color: color(Role::Primary),
        }
    );
    let Primitive::Text(label) = &primitives[5] else {
        panic!("the label");
    };
    assert_eq!(label.text, "Recent apps");
    assert_eq!(label.origin, Point::new(52.0, 18.0));
    assert_eq!(label.style.pixel_size, 16.0);
    assert_eq!(label.style.weight, FontWeight::Medium);
    assert_eq!(label.color, color(Role::OnSurface));
    assert_eq!(primitives[6], Primitive::PopGroup);
    assert_eq!(primitives.len(), 7);
}

#[test]
fn nothing_shows_the_dimmed_icon_alone() {
    let mut overviews = overviews();
    overviews.navigation.card.target = NavigationOutcome::None;
    overviews.navigation.card.scale = 1.0;
    let primitives = card(&overviews).expect("the card");
    // No label: the row is the icon, the card its least width 72.
    let flats = flatten(&primitives);
    let symbol = flats
        .iter()
        .find(|flat| matches!(flat.primitive, Primitive::Symbol { .. }))
        .expect("the icon");
    assert!(
        matches!(symbol.primitive, Primitive::Symbol { name: "expand_less", color, .. }
        if *color == color_of(Role::OnSurface).with_alpha(0.6))
    );
    // Centred in 72 × 56: (24, 16); the card at max(16, min(1280 − 72 − 16, 700 − 36)) = 664.
    assert_eq!(
        symbol.rect(),
        Some(Rect::new(664.0 + 24.0, 626.0 + 16.0, 24.0, 24.0))
    );
    assert!(
        !flats
            .iter()
            .any(|flat| matches!(flat.primitive, Primitive::Text(_)))
    );
}

fn color_of(role: Role) -> Color {
    color(role)
}

#[test]
fn the_card_is_clamped_to_the_output_and_rises_to_the_overview_point() {
    let mut overviews = overviews();
    overviews.navigation.card.target = NavigationOutcome::Previous;
    overviews.navigation.card.scale = 1.0;
    overviews.navigation.card.finger_x = 1270.0;
    overviews.navigation.card.up = 900.0;
    let primitives = card(&overviews).expect("the card");
    // "Previous window": 15 × 8 = 120; the card 24 + 8 + 120 + 40 = 192 wide, at 1280 − 192 − 16 = 1072; the rise
    // stops at the overview distance: 720 − 8 − 56 − 24 − 300 × 0.6 = 452.
    let Primitive::PushGroup(group) = &primitives[0] else {
        panic!("the card's group");
    };
    assert_eq!(group.transform, Transform::translate(1072.0, 452.0));
    assert!(matches!(
        &primitives[4],
        Primitive::Symbol {
            name: "arrow_back",
            ..
        }
    ));
    // At the left edge: 16 dp in.
    overviews.navigation.card.finger_x = 10.0;
    let primitives = card(&overviews).expect("the card");
    let Primitive::PushGroup(group) = &primitives[0] else {
        panic!("the card's group");
    };
    assert_eq!(group.transform.dx(), 16.0);
}

#[test]
fn the_card_leaves_sideways_or_down_and_fades() {
    let mut overviews = overviews();
    let card_state = &mut overviews.navigation.card;
    card_state.target = NavigationOutcome::Next;
    card_state.scale = 1.0;
    card_state.exit_x = -1.0;
    card_state.exit = 0.5;
    let primitives = card(&overviews).expect("the card");
    // "Next window": 11 × 8 = 88, the card 160 wide at 620, 0.5 × 96 to the left; opacity 1 × (1 − 0.5).
    let Primitive::PushGroup(group) = &primitives[0] else {
        panic!("the card's group");
    };
    assert_eq!(group.transform, Transform::translate(620.0 - 48.0, 626.0));
    assert_eq!(group.opacity, 0.5);
    // Nothing leaves downwards.
    let card_state = &mut overviews.navigation.card;
    card_state.target = NavigationOutcome::None;
    card_state.exit_x = 0.0;
    card_state.exit_y = 1.0;
    card_state.exit = 0.25;
    card_state.reach = 0.5;
    let primitives = card(&overviews).expect("the card");
    let Primitive::PushGroup(group) = &primitives[0] else {
        panic!("the card's group");
    };
    assert_eq!(group.transform, Transform::translate(664.0, 626.0 + 16.0));
    assert_eq!(group.opacity, 0.5 * 0.75);
    // Gone: nothing to draw.
    overviews.navigation.card.exit = 1.0;
    assert_eq!(card(&overviews), Some(Vec::new()));
}

#[test]
fn the_card_shows_only_on_its_output_while_shown() {
    let mut overviews = overviews();
    let theme = support::theme();
    let cx = SceneContext {
        theme: &theme,
        text: &support::FixedText,
        apps: &support::NoApps,
    };
    assert!(overviews.card_scene("DP-2", &cx).is_none());
    overviews.navigation.card.shown = false;
    assert!(overviews.card_scene(support::SCREEN, &cx).is_none());
    // Shown for an output the overviews do not have: nothing.
    overviews.navigation.card.shown = true;
    overviews.navigation.card.output = "DP-2".to_owned();
    assert!(overviews.card_scene("DP-2", &cx).is_none());
}
