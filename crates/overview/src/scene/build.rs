// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/desk_tile.rs (`TileAppIcon`: the app's theme icon, else the first letter of its name
//   on a tile)
//   crates/hyper-shell/src/widgets/folder_icon.rs (`initial`: the letter tile's character)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the items become primitives in draw order (docs/OVERVIEW.md section 5). Docs/OVERVIEW.md section 13 replaces
// the carousel's scene (the backdrop, the tiles with the wallpaper scaled into them, the miniatures, the add-desk
// buttons): the overview draws no background of its own, the work area keeps the scene's wallpaper (the renderer's
// background policy), and the overview draws over it, back to front, the dimming layer (the theme's scrim at
// `rows::dimming`), the rows from the outermost to the middle one, each with its label chip and dismiss button at its
// band's top-left (an empty desk's icon, the add-desk row's "+") and its covers in depth order (`covers::draw_order`:
// back to front, the outermost first), each cover the window's buffer with the window's rounding and the theme's shadow
// under its projective transform, no reflection; on the selected cover only the window chip (app icon and name) at its
// top-left with the menu sliding out of it and the close button at its top-right; Clear all at the work area's
// top-right; the carried copy; the move flight. An item's opacity becomes a group around it when it has children, else
// it multiplies its colour's alpha; items that are not visible, or whose opacity is 0, are left out.
//
// The compositor's pass element (render::pass::overview_pass_element) draws the scene over the wallpaper in the
// output's work area (the renderer keeps only the wallpaper there while the overview shows); while the root group's
// opacity (`content_opacity`) is below 1 (the fade when going home or closing) the renderer draws the workspace below
// the scene, as the shell's layer window let the desktop show through.
//
// The chips, the dismiss and close buttons, Clear all, the empty-desk icon, the scrim and the carried copy keep the
// shell's items (desk_tile.rs, recents_window.rs); the rows, the covers, the dimming, the window menu and the move
// flight are HyperWM's own (section 13), sized in scene::chrome.
//
// Owner (fleet Overview 2): unit overview2-scene; docs/OVERVIEW.md section 14. The architect kept the helpers the card
// shares.

//! The builder of the overview scene.

use crate::geometry::{Point, Rect, Size};
use crate::js;
use crate::model::entries;
use crate::overview::{MenuEntry, Overview};
use crate::overviews::Overviews;
use crate::profile::Profile;
use crate::rows;
use crate::scene::chrome::{
    BUTTON_ICON_DP, CHIP_ICON_DP, CHIP_TEXT_X_DP, CLEAR_ALL_LABEL, ChromeTarget, CoverChrome,
    EMPTY_TEXT, MENU_ICON_DP, MENU_LABEL_PADDING_DP, RowRef, centred, chip_style, chip_text_width,
    clear_all_style, decorations, menu_label, menu_style,
};
use crate::scene::icon::{AppIdentity, AppLookup, symbols};
use crate::scene::text::{FontWeight, TextMeasurer, TextStyle};
use crate::scene::theme::{Color, Role, Theme, tint};
use crate::scene::{Group, Primitive, RoundedRect, Scene, TextRun, Transform};

/// What the builder needs besides the overview's state.
pub struct SceneContext<'a> {
    /// The colours.
    pub theme: &'a Theme,
    /// Measures texts (chip labels, titles, Clear all, the card's label).
    pub text: &'a dyn TextMeasurer,
    /// App names and icon files.
    pub apps: &'a dyn AppLookup,
}

/// `initial(text)` of the shell's folder icon: the first character, upper-cased ("" for an empty text).
pub fn initial(text: &str) -> String {
    text.chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// A colour drawn by an item of `opacity`: its alpha multiplied.
pub(crate) fn faded(color: Color, opacity: f64) -> Color {
    Color {
        a: (f64::from(color.a) * opacity) as f32,
        ..color
    }
}

/// The primitives being written, with what every item reads.
pub(crate) struct Out<'a> {
    pub primitives: Vec<Primitive>,
    pub cx: &'a SceneContext<'a>,
}

impl<'a> Out<'a> {
    pub fn new(cx: &'a SceneContext<'a>) -> Out<'a> {
        Out {
            primitives: Vec::new(),
            cx,
        }
    }

    pub fn color(&self, role: Role) -> Color {
        self.cx.theme.color(role)
    }

    pub fn push(&mut self, group: Group) {
        self.primitives.push(Primitive::PushGroup(group));
    }

    pub fn pop(&mut self) {
        self.primitives.push(Primitive::PopGroup);
    }

    /// A rectangle's colour (nothing for a fully transparent one).
    pub fn fill(&mut self, rect: Rect, radius: f64, color: Color) {
        if color.a > 0.0 {
            self.primitives.push(Primitive::Fill {
                shape: RoundedRect::new(rect, radius),
                color,
            });
        }
    }

    /// A rectangle's border (nothing without width or colour).
    pub fn border(&mut self, rect: Rect, radius: f64, width: f64, color: Color) {
        if width > 0.0 && color.a > 0.0 {
            self.primitives.push(Primitive::Border {
                shape: RoundedRect::new(rect, radius),
                width,
                color,
            });
        }
    }

    /// An icon item of `size` at `(x, y)`.
    pub fn symbol(&mut self, name: &'static str, x: f64, y: f64, size: f64, color: Color) {
        if color.a > 0.0 {
            self.primitives.push(Primitive::Symbol {
                name,
                rect: Rect::new(x, y, size, size),
                size,
                color,
            });
        }
    }

    /// An icon of `size` centred by anchors in a parent rect.
    pub fn symbol_centred(&mut self, name: &'static str, parent: Rect, size: f64, color: Color) {
        let x = parent.x + centred(parent.width, size);
        let y = parent.y + centred(parent.height, size);
        self.symbol(name, x, y, size, color);
    }

    /// A text item at `origin`, elided at `max_width` when its width is assigned.
    pub fn text(
        &mut self,
        text: &str,
        origin: Point,
        max_width: Option<f64>,
        style: TextStyle,
        color: Color,
    ) {
        if color.a > 0.0 {
            self.primitives.push(Primitive::Text(TextRun {
                text: text.to_owned(),
                origin,
                max_width,
                style,
                color,
            }));
        }
    }

    /// A text item centred by anchors in a parent rect (its implicit size).
    pub fn text_centred(&mut self, text: &str, parent: Rect, style: TextStyle, color: Color) {
        let metrics = self.cx.text.measure(text, &style);
        let origin = Point::new(
            parent.x + centred(parent.width, metrics.width),
            parent.y + centred(parent.height, metrics.height),
        );
        self.text(text, origin, None, style, color);
    }

    /// `TileAppIcon` of `size` at `rect`: the app's theme icon, else the first letter of its name on a tile.
    pub fn app_icon(&mut self, rect: Rect, app: &AppIdentity, scale: f64) {
        let file = if app.icon.is_empty() {
            None
        } else {
            self.cx.apps.icon_file(&app.icon, rect.width, scale)
        };
        match file {
            Some(path) => self.primitives.push(Primitive::Image { path, dest: rect }),
            None => {
                self.fill(rect, rect.width * 0.28, self.color(Role::TertiaryContainer));
                let style = TextStyle {
                    pixel_size: js::pixel_size(rect.height * 0.5),
                    weight: FontWeight::Medium,
                };
                let color = self.color(Role::OnTertiaryContainer);
                self.text_centred(&initial(&app.name), rect, style, color);
            }
        }
    }
}

/// The shadow under a cover and the flying window, face-local: Material's raised level (6 dp down, 16 dp of blur, as
/// the carried copy's at its full lift) in the theme's shadow colour at 0.3, the shell's tiles' shadow alpha (starting
/// values, tuned by eye once the renderer draws them: docs/OVERVIEW.md section 13.2 item 10).
pub const COVER_SHADOW_ALPHA: f64 = 0.3;
/// The cover shadow's offset down, dp.
pub const COVER_SHADOW_OFFSET_DP: f64 = 6.0;
/// The cover shadow's blur, dp.
pub const COVER_SHADOW_BLUR_DP: f64 = 16.0;
/// A state layer over a hovered item: the content colour at this alpha (the shell's hover tints).
pub const HOVER_ALPHA: f64 = 0.08;
/// A state layer over the menu's entry with the keyboard focus.
pub const FOCUS_ALPHA: f64 = 0.12;

/// A rounded control's corner radius (a chip, Clear all, the window menu): the windows' rounding
/// (`decoration:rounding`, the one rounding setting of Settings, Appearance), at most half of the control's smaller
/// side, so that every rounded shape of the overview follows that one setting. Round icon buttons stay circles.
pub fn control_radius(window_radius: f64, rect: Rect) -> f64 {
    window_radius
        .min(rect.width / 2.0)
        .min(rect.height / 2.0)
        .max(0.0)
}

/// A cover's corner radius, face-local: the window's rounding, scaled with the face (the face is the
/// window's size scaled to fit the selected cover's box), at most half the face's smaller side.
pub fn cover_radius(window_radius: f64, window_width: f64, face: Size) -> f64 {
    let radius = if window_width > 0.0 && face.width > 0.0 {
        window_radius * face.width / window_width
    } else {
        window_radius
    };
    radius.min(face.width.min(face.height) / 2.0).max(0.0)
}

impl Out<'_> {
    /// A window's picture in its face (face-local, under the current group's transform): the shadow, then the
    /// window's buffer clipped to its rounded corners, no reflection.
    fn window_face(&mut self, address: &str, face: Size, radius: f64, dp: &dyn Fn(f64) -> f64) {
        let rect = Rect::new(0.0, 0.0, face.width, face.height);
        let shadow = faded(self.color(Role::Shadow), COVER_SHADOW_ALPHA);
        if shadow.a > 0.0 {
            self.primitives.push(Primitive::Shadow {
                shape: RoundedRect::new(rect, radius),
                offset: Point::new(0.0, dp(COVER_SHADOW_OFFSET_DP)),
                blur: dp(COVER_SHADOW_BLUR_DP),
                spread: 0.0,
                color: shadow,
            });
        }
        self.push(Group {
            transform: Transform::IDENTITY,
            opacity: 1.0,
            clip: Some(RoundedRect::new(rect, radius)),
        });
        self.primitives.push(Primitive::Window {
            address: address.to_owned(),
            dest: rect,
        });
        self.pop();
    }
}

/// The overview scene of one output, back to front (docs/OVERVIEW.md section 13): no backdrop and no wallpaper, the
/// dimming layer, the rows and their covers, the selected cover's chrome and menu, Clear all, the carried copy and the
/// move flight; output-local coordinates (the work area's origin added by a group around everything).
pub fn build(overview: &Overview, cx: &SceneContext) -> Scene {
    let area = overview.area();
    let view = overview.view();
    let whole = Rect::new(0.0, 0.0, view.width, view.height);
    let profile = overview.profile;
    let dp = move |value: f64| profile.dp(value);
    let cutout = profile.cutout_radius();
    let mut out = Out::new(cx);
    // The content item: the work area at the content's opacity. Nothing of its own is drawn behind it: the work area
    // keeps the scene's wallpaper (docs/OVERVIEW.md section 13.1 item 1).
    out.push(Group {
        transform: Transform::translate(area.x, area.y),
        opacity: overview.content_opacity,
        clip: None,
    });

    // The dimming layer between the wallpaper and the rows (section 13.2 item 9).
    // The pass element blurs what lies under the dimming (the wallpaper) while the renderer's blur is on
    // (`decoration:blur:enabled`); it finds the dimming as the content group's first primitive.
    let dim = faded(out.color(Role::Scrim), rows::dimming(overview.progress));
    out.fill(whole, cutout, dim);

    // The rows, the outermost first; the row a carried window would go to rises over the scrim.
    let order = overview.row_draw_order();
    let lifted = |row: &RowRef| match row {
        RowRef::Desk(index) => overview.scrim > 0.0 && overview.rows[*index].drop_target,
        RowRef::Add => overview.scrim > 0.0 && overview.pointer.drop_row == Some(-1),
    };
    for row in order.iter().filter(|row| !lifted(row)) {
        draw_row(&mut out, overview, *row, &dp);
    }

    // No desks left (EmptyRecentsMessageView).
    if overview.desks.is_empty() {
        let style = TextStyle {
            pixel_size: js::pixel_size(dp(16.0)),
            weight: FontWeight::Normal,
        };
        let color = out.color(Role::OnSurfaceVariant);
        out.text_centred(EMPTY_TEXT, whole, style, color);
    }

    // Clear all (ClearAllButton), at the work area's top-right, where it stays as the rows scroll.
    if !overview.desks.is_empty() && overview.chrome > 0.0 {
        let rect = overview.clear_all_rect();
        let hovered = overview.hover.targets.contains(&ChromeTarget::ClearAll);
        let base = out.color(Role::SecondaryContainer);
        let fill = if hovered {
            tint(
                base,
                out.color(Role::OnSecondaryContainer)
                    .with_alpha(HOVER_ALPHA),
            )
        } else {
            base
        };
        out.push(Group {
            transform: Transform::IDENTITY,
            opacity: overview.chrome,
            clip: None,
        });
        out.fill(rect, control_radius(overview.window_radius, rect), fill);
        let color = out.color(Role::OnSecondaryContainer);
        out.text_centred(CLEAR_ALL_LABEL, rect, clear_all_style(&profile), color);
        out.pop();
    }

    // The window menu, sliding out of the selected window's chip.
    draw_menu(&mut out, overview, &dp);

    // While a window is held, the rest of the overview dims under a scrim; the row it would go to rises above.
    if overview.scrim > 0.0 {
        let color = faded(out.color(Role::Scrim), overview.scrim);
        out.fill(whole, cutout, color);
        for row in order.iter().filter(|row| lifted(row)) {
            draw_row(&mut out, overview, *row, &dp);
        }
    }

    // The window held, lifted out of its row under the finger (TaskViewDragController's drag shadow).
    draw_carried(&mut out, overview, &dp);

    // The window flying to another row after "Move to desktop".
    if let Some(flight) = &overview.flight
        && overview.copy_fade > 0.0
    {
        let width = overview
            .desks
            .iter()
            .flat_map(|desk| desk.windows.iter())
            .find(|entry| entry.window.address == flight.address)
            .map_or(0.0, |entry| entry.width);
        let radius = cover_radius(overview.window_radius, width, flight.face);
        out.push(Group {
            transform: flight.transform,
            opacity: overview.copy_fade,
            clip: None,
        });
        out.window_face(&flight.address, flight.face, radius, &dp);
        out.pop();
    }

    out.pop();
    Scene {
        output: overview.output.clone(),
        work_area: area,
        primitives: out.primitives,
    }
}

/// One row: its covers back to front, each in its own group with the cover's projective transform (the selected one
/// with its chip and close button), then the row's own items under its transform: the drop target's border, an empty
/// desk's icon or the add-desk row's "+", the label chip and the dismiss button.
// The pass element samples the window buffers perspective-correctly under a cover's matrix and evaluates the rounded
// clip and the shadow in the face's coordinates (docs/OVERVIEW.md section 13.3): a cover draws into a layer in its
// face's coordinates, shown as a fine mesh under the cover's matrix.
fn draw_row(out: &mut Out, overview: &Overview, row: RowRef, dp: &dyn Fn(f64) -> f64) {
    let opacity = overview.row_opacity(row);
    if opacity <= 0.0 {
        return;
    }
    let profile = overview.profile;
    let chrome = overview.chrome;
    out.push(Group {
        transform: Transform::IDENTITY,
        opacity,
        clip: None,
    });
    match row {
        RowRef::Desk(index) => {
            let state = &overview.rows[index];
            let selected = overview
                .cover_chrome()
                .filter(|cover| cover.row == index as i64);
            for cover_index in overview.cover_draw_order(index) {
                let cover = &state.covers[cover_index];
                let width = state
                    .desk
                    .windows
                    .get(cover.entry)
                    .map_or(0.0, |entry| entry.width);
                let radius = cover_radius(overview.window_radius, width, cover.face);
                out.push(Group {
                    transform: cover.transform,
                    opacity: 1.0,
                    clip: None,
                });
                out.window_face(&cover.address, cover.face, radius, dp);
                if let Some(chrome_rects) = &selected
                    && chrome_rects.address == cover.address
                    && chrome > 0.0
                {
                    draw_cover_chrome(out, overview, chrome_rects, cover.entry, index, dp);
                }
                out.pop();
            }
            out.push(Group {
                transform: state.place.transform,
                opacity: 1.0,
                clip: None,
            });
            let band = state.place.band;
            if state.drop_target {
                drop_border(out, overview, band, dp);
            }
            if state.covers.is_empty() {
                let size = dp(48.0).min(band.width.min(band.height) * 0.25);
                let name = if state.desk.desk.pending {
                    symbols::ADD
                } else {
                    symbols::DESKTOP_WINDOWS
                };
                let alpha = 0.6 * decorations(overview.progress);
                let color = faded(out.color(Role::OnSurface), alpha);
                out.symbol_centred(name, band, size, color);
            }
            if chrome > 0.0
                && let Some(rects) = overview.row_chrome(index as i64)
            {
                out.push(Group {
                    transform: Transform::IDENTITY,
                    opacity: chrome,
                    clip: None,
                });
                let label = entries::desk_label(&state.desk.desk.name);
                draw_chip(
                    out,
                    &profile,
                    overview.window_radius,
                    rects.chip,
                    None,
                    &label,
                    false,
                    dp,
                );
                if !state.committed {
                    let hovered = overview
                        .hover
                        .targets
                        .contains(&ChromeTarget::Dismiss(index as i64));
                    draw_button(out, rects.dismiss, hovered, BUTTON_ICON_DP, dp);
                }
                out.pop();
            }
            out.pop();
        }
        RowRef::Add => {
            let Some(place) = overview.add_row_place() else {
                out.pop();
                return;
            };
            out.push(Group {
                transform: place.transform,
                opacity: 1.0,
                clip: None,
            });
            let band = place.band;
            if overview.pointer.drop_row == Some(-1) {
                drop_border(out, overview, band, dp);
            }
            // The add-desk button's look: "+" on a circle 20 dp larger than it.
            let alpha = chrome * overview.add_alpha;
            if alpha > 0.0 {
                let size = dp(48.0).min(band.width.min(band.height) * 0.25);
                let circle = size + dp(20.0);
                let centre = band.center();
                out.push(Group {
                    transform: Transform::IDENTITY,
                    opacity: alpha,
                    clip: None,
                });
                let color = out.color(Role::SurfaceContainerHigh);
                out.fill(
                    Rect::new(
                        centre.x - circle / 2.0,
                        centre.y - circle / 2.0,
                        circle,
                        circle,
                    ),
                    circle / 2.0,
                    color,
                );
                let color = out.color(Role::OnSurface);
                out.symbol_centred(symbols::ADD, band, size, color);
                out.pop();
            }
            out.pop();
        }
    }
    out.pop();
}

/// The border around the row a carried window would go to (`task_hover_focus_border_width` 3 dp,
/// `task_hover_focus_offset_size` 2 dp, in the primary colour), around its band, row-local.
fn drop_border(out: &mut Out, overview: &Overview, band: Rect, dp: &dyn Fn(f64) -> f64) {
    let grow = dp(2.0 + 3.0);
    let rect = Rect::new(
        band.x - grow,
        band.y - grow,
        band.width + 2.0 * grow,
        band.height + 2.0 * grow,
    );
    let color = out.color(Role::Primary);
    out.border(rect, overview.window_radius + grow, dp(3.0), color);
}

/// A chip: the shell's desk chip (`surfaceContainerHighest` at 0.94, tinted when hovered) with the corners of
/// [`control_radius`], its icon (the desk symbol, or an app's icon) 8 dp from its start, its label 40 dp from its start,
/// elided to the chip.
#[allow(clippy::too_many_arguments)]
fn draw_chip(
    out: &mut Out,
    profile: &Profile,
    window_radius: f64,
    rect: Rect,
    app: Option<(&AppIdentity, f64)>,
    label: &str,
    hovered: bool,
    dp: &dyn Fn(f64) -> f64,
) {
    if rect.width <= 0.0 {
        return;
    }
    let base = out.color(Role::SurfaceContainerHighest).with_alpha(0.94);
    let fill = if hovered {
        tint(base, out.color(Role::OnSurface).with_alpha(HOVER_ALPHA))
    } else {
        base
    };
    out.push(Group {
        transform: Transform::IDENTITY,
        opacity: 1.0,
        clip: Some(RoundedRect::new(rect, control_radius(window_radius, rect))),
    });
    out.fill(rect, control_radius(window_radius, rect), fill);
    let icon = dp(CHIP_ICON_DP);
    let icon_y = rect.y + centred(rect.height, icon);
    match app {
        Some((app, scale)) => {
            out.app_icon(Rect::new(rect.x + dp(8.0), icon_y, icon, icon), app, scale)
        }
        None => {
            let color = out.color(Role::OnSurface);
            out.symbol(
                symbols::DESKTOP_WINDOWS,
                rect.x + dp(8.0),
                icon_y,
                icon,
                color,
            );
        }
    }
    let style = chip_style(profile);
    let metrics = out.cx.text.measure(label, &style);
    let color = out.color(Role::OnSurface);
    out.text(
        label,
        Point::new(
            rect.x + dp(CHIP_TEXT_X_DP),
            rect.y + centred(rect.height, metrics.height),
        ),
        Some(chip_text_width(rect.width, profile)),
        style,
        color,
    );
    out.pop();
}

/// A dismiss or close button: the shell's dismiss button, a circle on the primary colour (tinted by its text colour
/// at 0.12 when hovered) with a close icon `icon` dp wide: every X button is a 36 dp circle with a 27 dp icon.
fn draw_button(out: &mut Out, rect: Rect, hovered: bool, icon: f64, dp: &dyn Fn(f64) -> f64) {
    let base = out.color(Role::Primary);
    let fill = if hovered {
        tint(base, out.color(Role::OnPrimary).with_alpha(0.12))
    } else {
        base
    };
    out.push(Group {
        transform: Transform::IDENTITY,
        opacity: 1.0,
        clip: None,
    });
    out.fill(rect, rect.width / 2.0, fill);
    let color = out.color(Role::OnPrimary);
    out.symbol_centred(symbols::CLOSE, rect, dp(icon), color);
    out.pop();
}

/// The selected cover's chrome, face-local: the window chip (the app's icon and name) at its top-left, tinted while
/// hovered or while its menu is open, and the close button at its top-right, at the chrome's opacity.
fn draw_cover_chrome(
    out: &mut Out,
    overview: &Overview,
    rects: &CoverChrome,
    entry: usize,
    row: usize,
    dp: &dyn Fn(f64) -> f64,
) {
    let window = overview.rows[row].desk.windows.get(entry);
    let app = out
        .cx
        .apps
        .identity(window.map_or("", |window| window.app_id.as_str()));
    let targets = &overview.hover.targets;
    let chip_hovered = targets.contains(&ChromeTarget::WindowChip {
        row: rects.row,
        address: rects.address.clone(),
    }) || (overview.menu.open() && overview.menu.address == rects.address);
    let close_hovered = targets.contains(&ChromeTarget::CloseWindow {
        row: rects.row,
        address: rects.address.clone(),
    });
    out.push(Group {
        transform: Transform::IDENTITY,
        opacity: overview.chrome,
        clip: None,
    });
    let label = app.name.clone();
    draw_chip(
        out,
        &overview.profile,
        overview.window_radius,
        rects.chip,
        Some((&app, overview.profile.scale)),
        &label,
        chip_hovered,
        dp,
    );
    draw_button(out, rects.close, close_hovered, BUTTON_ICON_DP, dp);
    out.pop();
}

/// The window menu (view coordinates): Material's raised shadow, its panel cut to the slide, its entries (the keyboard
/// focus and the hover as state layers), "Move to desktop" with its arrow.
fn draw_menu(out: &mut Out, overview: &Overview, dp: &dyn Fn(f64) -> f64) {
    let Some(menu) = overview.menu_chrome() else {
        return;
    };
    if menu.panel.height <= 0.0 {
        return;
    }
    let radius = control_radius(overview.window_radius, menu.panel);
    let shadow = faded(out.color(Role::Shadow), COVER_SHADOW_ALPHA);
    out.primitives.push(Primitive::Shadow {
        shape: RoundedRect::new(menu.panel, radius),
        offset: Point::new(0.0, dp(COVER_SHADOW_OFFSET_DP)),
        blur: dp(COVER_SHADOW_BLUR_DP),
        spread: 0.0,
        color: shadow,
    });
    out.push(Group {
        transform: Transform::IDENTITY,
        opacity: 1.0,
        clip: Some(RoundedRect::new(menu.panel, radius)),
    });
    let color = out.color(Role::SurfaceContainer);
    out.fill(menu.panel, radius, color);
    let style = menu_style(&overview.profile);
    let on_surface = out.color(Role::OnSurface);
    let padding = dp(MENU_LABEL_PADDING_DP);
    for (index, (entry, rect)) in menu.entries.iter().enumerate() {
        if overview.menu.keyboard && overview.menu.focus == index {
            out.fill(*rect, 0.0, on_surface.with_alpha(FOCUS_ALPHA));
        } else if overview
            .hover
            .targets
            .contains(&ChromeTarget::Menu(entry.clone()))
        {
            out.fill(*rect, 0.0, on_surface.with_alpha(HOVER_ALPHA));
        }
        let label = menu_label(entry);
        let metrics = out.cx.text.measure(label, &style);
        let arrow = matches!(entry, MenuEntry::MoveToDesktop);
        let trailing = if arrow {
            dp(MENU_ICON_DP) + padding
        } else {
            0.0
        };
        out.text(
            label,
            Point::new(
                rect.x + padding,
                rect.y + centred(rect.height, metrics.height),
            ),
            Some((rect.width - 2.0 * padding - trailing).max(0.0)),
            style,
            on_surface,
        );
        if arrow {
            let icon = dp(MENU_ICON_DP);
            out.symbol(
                symbols::ARROW_FORWARD,
                rect.x + rect.width - padding - icon,
                rect.y + centred(rect.height, icon),
                icon,
                on_surface,
            );
        }
    }
    out.pop();
}

/// The window held: lifted (1.05 at full lift) and shrunk (0.55 over a row) about the point the finger holds, which
/// stays under the finger; Material's level 4 shadow while lifted; the picture clipped to its rounded corners with a
/// 2 dp primary outline; at `copy_fade`.
fn draw_carried(out: &mut Out, overview: &Overview, dp: &dyn Fn(f64) -> f64) {
    let pointer = &overview.pointer;
    if pointer.carried.is_empty() || overview.copy_fade <= 0.0 {
        return;
    }
    let size = pointer.carried_size;
    let top_left = overview.carried_position();
    let grip = pointer.grip;
    let scale = (1.0 + 0.05 * overview.lift) * overview.shrink;
    out.push(Group {
        transform: Transform::translate(top_left.x, top_left.y)
            .then(Transform::scale_about(grip, scale)),
        opacity: overview.copy_fade,
        clip: None,
    });
    let rect = Rect::new(0.0, 0.0, size.width, size.height);
    let radius = overview
        .window_radius
        .min(size.width / 2.0)
        .min(size.height / 2.0)
        .max(0.0);
    let shadow = faded(out.color(Role::Shadow), 0.5 * overview.lift);
    if shadow.a > 0.0 {
        out.primitives.push(Primitive::Shadow {
            shape: RoundedRect::new(rect, radius),
            offset: Point::new(0.0, dp(6.0) * overview.lift),
            blur: dp(16.0) * overview.lift,
            spread: 0.0,
            color: shadow,
        });
    }
    out.push(Group {
        transform: Transform::IDENTITY,
        opacity: 1.0,
        clip: Some(RoundedRect::new(rect, radius)),
    });
    let color = out.color(Role::SurfaceContainerHigh);
    out.fill(rect, radius, color);
    out.primitives.push(Primitive::Window {
        address: pointer.carried.clone(),
        dest: rect,
    });
    out.pop();
    let color = out.color(Role::Primary);
    out.border(rect, radius, dp(2.0), color);
    out.pop();
}

impl Overviews {
    /// The scene of `output`'s overview, `None` while it does not show.
    pub fn scene(&self, output: &str, cx: &SceneContext) -> Option<Scene> {
        let overview = self.outputs.get(output)?;
        overview.shown().then(|| build(overview, cx))
    }
}
