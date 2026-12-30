// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (the `decorations` binding, `clear_all_size`, Clear all's size)
//   crates/hyper-shell/src/recents/desk_tile.rs (the desk's chip: `icon_app_chip_view.xml` collapsed, 36 dp high,
//   44 dp touch first, a 24 dp icon 8 dp from its start, 14 sp text 40 dp from its start, at most 86 dp of text and
//   156 dp in all, shown only with more than 40 dp of room; the dismiss button: `task_dismiss_button.xml`, 24 dp on
//   the primary colour, an 18 dp icon, taking presses 4 dp beyond its circle)
//   crates/hypertk/src/item.rs of HyperTK (`centre_of`: Qt's `anchors.alignWhenCentered`, which the shell's items
//   rely on)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// Clear all follows Launcher3's ClearAllButton (AOSP android17-qpr2-release), as the shell's files describe it.
//
// PORT: the geometry of the buttons is shared by the scene (drawing) and the input (`chrome_at`: the TapHandlers' and
// HoverHandlers' areas), where the shell's items carried both. Hit testing follows HyperTK's delivery: items in reverse
// paint order, invisible or disabled items take nothing. Docs/OVERVIEW.md section 13 replaces the carousel's chrome
// (the tiles' radius blend, chips, borders, dismiss buttons, the miniatures' headers and close buttons, the add-desk
// buttons): HyperWM's own chrome is each row's label chip and dismiss button at its band's top-left, Clear all at the
// work area's top-right, and on the selected cover only the window chip at its top-left (app icon and name, which
// opens the window menu sliding out of it) and the close button at its top-right; hit tests map points back through the
// inverse of each item's transform and find nothing where the inverse mapping has w ≤ 0 (section 13.3). The chips and
// the buttons keep the shell's sizes; the dismiss button follows the row's chip. The window menu is HyperWM's own,
// sized as Material's menus are specified (a width of 56 dp steps between 112 dp and 280 dp, 8 dp above and below its
// entries, 12 dp beside its labels, a 4 dp corner), with the overview's 48 dp touch and 40 dp pointer heights for its
// entries (as Clear all has); a touch-first output takes a button's taps up to Material's 48 dp touch target. The
// chips keep the width of the shell's chip with its widest label and the menu one width, so that every button stands
// where a hit test, which measures no text, finds it.
//
// Owner (fleet Overview 2): unit overview2-scene; docs/OVERVIEW.md section 14. The architect wrote `ChromeTarget`, the
// strings, the types and the signatures.

//! The chrome's geometry: the rows' chips and dismiss buttons, Clear all, the selected window's chip, close button and
//! menu, and their hit areas.

use crate::geometry::{Point, Rect, Size};
use crate::js;
use crate::overview::{MenuEntry, Overview, Phase};
use crate::profile::Profile;
use crate::rows::{self, RowPlace};
use crate::scene::Transform;
use crate::scene::text::{FontWeight, TextMeasurer, TextStyle};

/// Clear all's label.
pub const CLEAR_ALL_LABEL: &str = "Clear all";
/// The text shown without desks.
pub const EMPTY_TEXT: &str = "No recent items";
/// The window menu's entry that opens the desks' list (docs/OVERVIEW.md section 13.1 item 5).
pub const MOVE_TO_DESKTOP_LABEL: &str = "Move to desktop";
/// The desks' list's last entry (docs/OVERVIEW.md section 13.2 item 2).
pub const NEW_DESKTOP_LABEL: &str = "New desktop";
/// The window menu's "Fullscreen" entry.
pub const FULLSCREEN_LABEL: &str = "Fullscreen";
/// The window menu's "Kill" entry.
pub const KILL_LABEL: &str = "Kill";

/// A chip's distance from the corner it stands in, dp (the shell's desk chip).
pub const CHIP_INSET_DP: f64 = 8.0;
/// A chip's height, dp: the X buttons' diameter, so that a chip and its X button stand as one line (touch first too;
/// there its hit area grows by [`CHIP_HIT_TOUCH_DP`] instead).
pub const CHIP_HEIGHT_DP: f64 = BUTTON_DP;
/// How far beyond its rect a chip takes presses on a touch-first output, dp: up to Material's 48 dp touch target.
pub const CHIP_HIT_TOUCH_DP: f64 = (48.0 - CHIP_HEIGHT_DP) / 2.0;
/// A chip's icon, dp, 8 dp from the chip's start.
pub const CHIP_ICON_DP: f64 = 24.0;
/// Where a chip's label starts, dp: 8 dp, the icon, 8 dp.
pub const CHIP_TEXT_X_DP: f64 = 8.0 + 24.0 + 8.0;
/// The widest a chip's label gets before it is elided, dp.
pub const CHIP_TEXT_MAX_DP: f64 = 86.0;
/// The widest a chip gets, dp.
pub const CHIP_MAX_DP: f64 = 156.0;
/// A chip shows only with more room than this, dp.
pub const CHIP_MIN_ROOM_DP: f64 = 40.0;
/// The circle of every X button of the overview (a desk's dismiss button, a window's close button), dp: the one size
/// of the desktop's X buttons.
pub const BUTTON_DP: f64 = 36.0;
/// Their icon, dp.
pub const BUTTON_ICON_DP: f64 = 27.0;
/// How far beyond its circle a button takes a pointer's presses, dp (the shell's dismiss area).
pub const BUTTON_HIT_DP: f64 = 4.0;
/// How far beyond its circle a button takes presses on a touch-first output, dp: room for a finger around the
/// circle.
pub const BUTTON_HIT_TOUCH_DP: f64 = 12.0;
/// The close button's distance from the cover's top and right edges, dp: the chip's inset, so that the window chip and
/// the X button stand on one line.
pub const CLOSE_INSET_DP: f64 = CHIP_INSET_DP;
/// The window menu's gap below the window chip, dp.
pub const MENU_GAP_DP: f64 = 4.0;
/// The window menu's room above its first and below its last entry, dp.
pub const MENU_PADDING_DP: f64 = 8.0;
/// The room beside a menu entry's label, dp.
pub const MENU_LABEL_PADDING_DP: f64 = 12.0;
/// A menu entry's height for a pointer, dp.
pub const MENU_ITEM_DP: f64 = 40.0;
/// A menu entry's height on a touch-first output, dp.
pub const MENU_ITEM_TOUCH_DP: f64 = 48.0;
/// The window menu's width, dp: Material's menu widths are steps of 56 dp from 112 dp to 280 dp; 224 dp holds "Move
/// to desktop" with its arrow and the desks' labels (longer names are elided). It does not follow its labels, so that
/// a hit test, which measures no text, finds its entries where they are drawn.
pub const MENU_WIDTH_DP: f64 = 224.0;
/// The trailing arrow of "Move to desktop", dp.
pub const MENU_ICON_DP: f64 = 24.0;

/// A button of the overview (the items with a TapHandler). The add-desk row is no button: it is a row of the pointer
/// area (index -1), so that a drag that starts on it scrolls the rows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChromeTarget {
    /// Clear all, at the work area's top-right corner.
    ClearAll,
    /// A row's dismiss button, by desk index.
    Dismiss(i64),
    /// The selected window's chip (app icon and name) at its cover's top-left: it opens the window menu.
    WindowChip {
        /// The row (desk index).
        row: i64,
        /// The window.
        address: String,
    },
    /// The selected window's close button at its cover's top-right: the close request.
    CloseWindow {
        /// The row (desk index).
        row: i64,
        /// The window.
        address: String,
    },
    /// An entry of the open window menu.
    Menu(MenuEntry),
}

/// `decorations`: `clamp(2·progress − 1, 0, 1)`.
pub fn decorations(progress: f64) -> f64 {
    (progress * 2.0 - 1.0).clamp(0.0, 1.0)
}

/// Clear all's label style: pixel size `round(dp×14)`, MEDIUM.
pub fn clear_all_style(profile: &Profile) -> TextStyle {
    TextStyle {
        pixel_size: js::pixel_size(profile.dpx(14.0)),
        weight: FontWeight::Medium,
    }
}

/// `clearAllSize`: the label's implicit width (pixel size `round(dp×14)`, MEDIUM) + dp×48, by dp×48 when touch first,
/// else dp×40.
pub fn clear_all_size(text: &dyn TextMeasurer, profile: &Profile) -> Size {
    let label = text.measure(CLEAR_ALL_LABEL, &clear_all_style(profile));
    Size::new(
        label.width + profile.dpx(48.0),
        profile.dpx(if profile.touch_first { 48.0 } else { 40.0 }),
    )
}

/// A chip's label style: pixel size `round(dp(14))`, MEDIUM.
pub fn chip_style(profile: &Profile) -> TextStyle {
    TextStyle {
        pixel_size: js::pixel_size(profile.dp(14.0)),
        weight: FontWeight::Medium,
    }
}

/// A menu entry's label style: pixel size `round(dp(14))`, normal.
pub fn menu_style(profile: &Profile) -> TextStyle {
    TextStyle {
        pixel_size: js::pixel_size(profile.dp(14.0)),
        weight: FontWeight::Normal,
    }
}

/// Where Qt's anchors put the centre of a length (`anchors.alignWhenCentered`, default true): a length whose whole part
/// is odd is centred at `(length + 1) / 2`.
fn centre_of(length: f64) -> f64 {
    if (length.trunc() as i64) % 2 != 0 {
        (length + 1.0) / 2.0
    } else {
        length / 2.0
    }
}

/// The position of an item of length `inner` centred in its parent of length `outer` by an anchor (`centerIn`,
/// `verticalCenter`, `horizontalCenter`): Qt's centre, then whole pixels.
pub fn centred(outer: f64, inner: f64) -> f64 {
    js::round(centre_of(outer) - centre_of(inner))
}

/// A chip's width: the shell's chip with its widest label, `24 dp + 8 dp + 86 dp + 20 dp`, at most its room. The
/// chips keep this width whatever their label (elided to [`CHIP_TEXT_MAX_DP`]), so that the buttons beside and on them
/// stand where a hit test, which measures no text, finds them.
pub fn chip_width(room: f64, profile: &Profile) -> f64 {
    let dp = |value: f64| profile.dp(value);
    let full = dp(CHIP_ICON_DP) + dp(8.0) + dp(CHIP_TEXT_MAX_DP) + dp(20.0);
    room.min(full).min(dp(CHIP_MAX_DP)).max(0.0)
}

/// A chip's height: [`CHIP_HEIGHT_DP`], the X buttons' diameter, touch first too.
pub fn chip_height(profile: &Profile) -> f64 {
    profile.dp(CHIP_HEIGHT_DP)
}

/// A chip's hit area: its rect, grown by [`CHIP_HIT_TOUCH_DP`] on every side touch first.
pub fn chip_hit_area(chip: Rect, profile: &Profile) -> Rect {
    let grow = if profile.touch_first {
        profile.dp(CHIP_HIT_TOUCH_DP)
    } else {
        0.0
    };
    Rect::new(
        chip.x - grow,
        chip.y - grow,
        chip.width + 2.0 * grow,
        chip.height + 2.0 * grow,
    )
}

/// A chip's label width for a chip `width` wide: from [`CHIP_TEXT_X_DP`] to 12 dp before the chip's end, at most
/// [`CHIP_TEXT_MAX_DP`] (the shell's `min(room − 52 dp, 86 dp)` with the chip's room).
pub fn chip_text_width(width: f64, profile: &Profile) -> f64 {
    let dp = |value: f64| profile.dp(value);
    (width - dp(CHIP_TEXT_X_DP) - dp(12.0))
        .min(dp(CHIP_TEXT_MAX_DP))
        .max(0.0)
}

/// A button's hit area: its circle grown by [`BUTTON_HIT_DP`] ([`BUTTON_HIT_TOUCH_DP`] touch first) on every side.
pub fn button_hit_area(button: Rect, profile: &Profile) -> Rect {
    let grow = profile.dp(if profile.touch_first {
        BUTTON_HIT_TOUCH_DP
    } else {
        BUTTON_HIT_DP
    });
    Rect::new(
        button.x - grow,
        button.y - grow,
        button.width + 2.0 * grow,
        button.height + 2.0 * grow,
    )
}

/// What the rows are, in the scene's drawing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowRef {
    /// A desk's row, by desk index.
    Desk(usize),
    /// The add-desk row (index -1).
    Add,
}

/// A row's chrome: its label chip (`Desktop N`) and its dismiss button at its band's top-left, row-local, with the
/// row's transform and opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowChrome {
    /// The row (desk index).
    pub index: i64,
    /// Row-local to view coordinates.
    pub transform: Transform,
    /// The row's opacity (its dimming, the dismiss fade, the launch's fade); the chrome multiplies it by
    /// `Overview::chrome`.
    pub opacity: f64,
    /// The label chip, row-local.
    pub chip: Rect,
    /// The dismiss button, row-local.
    pub dismiss: Rect,
    /// The dismiss button takes taps (the row is not committed and its chrome shows).
    pub dismiss_enabled: bool,
}

/// The selected cover's chrome, face-local (the cover's transform maps it to the view): the window chip at its
/// top-left and the close button at its top-right (docs/OVERVIEW.md section 13.2 item 1).
#[derive(Debug, Clone, PartialEq)]
pub struct CoverChrome {
    /// The row (desk index).
    pub row: i64,
    /// The window.
    pub address: String,
    /// Face-local to view coordinates.
    pub transform: Transform,
    /// The window chip (app icon and name), face-local.
    pub chip: Rect,
    /// The close button, face-local.
    pub close: Rect,
}

/// The open window menu's geometry, view coordinates: its panel sliding out of the window chip and its entries' rects
/// in `Overview::menu_entries()`'s order.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuChrome {
    /// The panel (at the menu's slide).
    pub panel: Rect,
    /// The entries and their rects.
    pub entries: Vec<(MenuEntry, Rect)>,
}

/// A menu entry's label.
pub fn menu_label(entry: &MenuEntry) -> &str {
    match entry {
        MenuEntry::MoveToDesktop => MOVE_TO_DESKTOP_LABEL,
        MenuEntry::Desk { label, .. } => label,
        MenuEntry::NewDesktop => NEW_DESKTOP_LABEL,
        MenuEntry::Fullscreen => FULLSCREEN_LABEL,
        MenuEntry::Kill => KILL_LABEL,
    }
}

impl Overview {
    /// The anchor row's windows fly between their places and their covers (a swipe, a settle, the opening, a launch,
    /// the shrink home): the anchor row is drawn over the others.
    pub fn windows_fly(&self) -> bool {
        matches!(
            self.phase,
            Phase::Gesture | Phase::Settling | Phase::Opening | Phase::Launching | Phase::Homing
        )
    }

    /// The add-desk row's place (index -1, below index 0: docs/OVERVIEW.md section 13.2 item 8), `None` while it does
    /// not show (no number for a new desk, or no desks): the machine's `add_row`, which it keeps with the transition
    /// applied as to the rows beside the anchor row (it has no `RowState`).
    pub fn add_row_place(&self) -> Option<RowPlace> {
        if self.add_desk_side().is_none() || self.desks.is_empty() {
            return None;
        }
        self.add_row
    }

    /// How opaque row `row` is drawn: lowered by its dim, its leaving fade (`RowState::opacity`) and, while a launch
    /// runs, by the progress for every row but the launched one (the shell's tiles' `fade`).
    pub fn row_opacity(&self, row: RowRef) -> f64 {
        let launching = self.phase == Phase::Launching;
        match row {
            RowRef::Desk(index) => {
                let Some(state) = self.rows.get(index) else {
                    return 0.0;
                };
                let fade = if launching && index != self.anchor_index() {
                    self.progress
                } else {
                    1.0
                };
                ((1.0 - state.place.dim) * state.opacity(self.view().width) * fade).clamp(0.0, 1.0)
            }
            RowRef::Add => {
                let Some(place) = self.add_row_place() else {
                    return 0.0;
                };
                let fade = if launching { self.progress } else { 1.0 };
                ((1.0 - place.dim) * fade).clamp(0.0, 1.0)
            }
        }
    }

    /// The rows that show (inside the view, not gone), back to front: the outermost first, the middle one last; the
    /// anchor row last of all while its windows fly (docs/OVERVIEW.md section 14.4.6).
    pub fn row_draw_order(&self) -> Vec<RowRef> {
        let mut shown: Vec<(f64, RowRef)> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.place.visible && !row.gone)
            .map(|(index, row)| (row.place.offset, RowRef::Desk(index)))
            .collect();
        if let Some(place) = self.add_row_place()
            && place.visible
        {
            shown.push((place.offset, RowRef::Add));
        }
        let offsets: Vec<f64> = shown.iter().map(|(offset, _)| *offset).collect();
        let mut order: Vec<RowRef> = crate::covers::draw_order(&offsets)
            .into_iter()
            .map(|index| shown[index].1)
            .collect();
        if self.windows_fly() {
            let anchor = RowRef::Desk(self.anchor_index());
            if let Some(found) = order.iter().position(|row| *row == anchor) {
                let anchor = order.remove(found);
                order.push(anchor);
            }
        }
        order
    }

    /// The visible covers of row `index` (a desk index into `rows`), back to front (`covers::draw_order` of their
    /// offsets from the row's scroll), as indices into its `covers`.
    pub fn cover_draw_order(&self, index: usize) -> Vec<usize> {
        let Some(row) = self.rows.get(index) else {
            return Vec::new();
        };
        let offsets: Vec<f64> = (0..row.covers.len())
            .map(|cover| cover as f64 - row.scroll.value)
            .collect();
        crate::covers::draw_order(&offsets)
            .into_iter()
            .filter(|cover| row.covers[*cover].visible)
            .collect()
    }

    /// The buttons take taps now: the overview is Open and its chrome more than half in.
    fn chrome_enabled(&self) -> bool {
        self.phase == Phase::Open && self.chrome > 0.5
    }

    /// A row's chip in its band, row-local: at the band's top-left, its room the band's width less the dismiss button
    /// and the gap before it.
    pub fn row_chip(&self, band: Rect) -> Rect {
        let dp = |value: f64| self.profile.dp(value);
        let room = band.width - dp(BUTTON_DP) - dp(CHIP_INSET_DP);
        Rect::new(
            band.x,
            band.y,
            chip_width(room, &self.profile),
            chip_height(&self.profile),
        )
    }

    /// The chrome of row `index` (a desk index), `None` without that row: the chip at its band's top-left, the dismiss
    /// button 8 dp after it, centred on it.
    pub fn row_chrome(&self, index: i64) -> Option<RowChrome> {
        let position = usize::try_from(index).ok()?;
        let row = self.rows.get(position)?;
        let chip = self.row_chip(row.place.band);
        let dp = |value: f64| self.profile.dp(value);
        let button = dp(BUTTON_DP);
        // Centred on the chip, or level with its top when taller than the chip (it hangs below, inside the row).
        let dismiss = Rect::new(
            chip.x + chip.width + dp(CHIP_INSET_DP),
            chip.y + centred(chip.height, button).max(0.0),
            button,
            button,
        );
        let opacity = self.row_opacity(RowRef::Desk(position));
        Some(RowChrome {
            index,
            transform: row.place.transform,
            opacity,
            chip,
            dismiss,
            dismiss_enabled: self.chrome_enabled()
                && row.place.visible
                && !row.committed
                && !row.gone
                && opacity > 0.0,
        })
    }

    /// The selected row and its selected cover, when that cover shows.
    pub fn selected_cover_state(&self) -> Option<(i64, &crate::overview::CoverState)> {
        let row = self.selected_row();
        let state = self.row(row)?;
        if !state.place.visible || state.committed || state.gone {
            return None;
        }
        let cover = state.covers.get(self.selected_cover(row)?)?;
        cover.visible.then_some((row, cover))
    }

    /// The selected cover's chrome, `None` without a selected cover (an empty or the add-desk row selected) or while
    /// it does not show: the window chip 8 dp from the face's top-left corner (no chip on a face too narrow for one),
    /// the close button ([`BUTTON_DP`]) [`CLOSE_INSET_DP`] from its right edge, centred on the chip, but never
    /// nearer the face's top edge than [`CLOSE_INSET_DP`] (a button taller than the chip hangs below it).
    pub fn cover_chrome(&self) -> Option<CoverChrome> {
        let (row, cover) = self.selected_cover_state()?;
        let dp = |value: f64| self.profile.dp(value);
        let button = dp(BUTTON_DP);
        let inset = dp(CHIP_INSET_DP);
        let close_x = cover.face.width - button - dp(CLOSE_INSET_DP);
        // The chip's room: from its inset to 8 dp before the close button.
        let room = close_x - 2.0 * inset;
        let height = chip_height(&self.profile);
        let chip = if room > dp(CHIP_MIN_ROOM_DP) {
            Rect::new(inset, inset, chip_width(room, &self.profile), height)
        } else {
            Rect::default()
        };
        Some(CoverChrome {
            row,
            address: cover.address.clone(),
            transform: cover.transform,
            chip,
            close: Rect::new(
                close_x,
                (inset + centred(height, button)).max(dp(CLOSE_INSET_DP)),
                button,
                button,
            ),
        })
    }

    /// The open window menu's geometry, `None` while it is closed (or its window is not the selected one that shows):
    /// [`MENU_WIDTH_DP`] wide (at most the view's width), its entries [`MENU_ITEM_DP`] high ([`MENU_ITEM_TOUCH_DP`]
    /// touch first) with [`MENU_PADDING_DP`] above and below them; below the window chip's bottom-left corner in the
    /// view, [`MENU_GAP_DP`] under it, kept inside the view; its panel cut to the menu's slide of its height from the
    /// top.
    pub fn menu_chrome(&self) -> Option<MenuChrome> {
        if !self.menu.open() || self.menu.slide <= 0.0 {
            return None;
        }
        let chrome = self.cover_chrome()?;
        if chrome.address != self.menu.address {
            return None;
        }
        let dp = |value: f64| self.profile.dp(value);
        let list = self.menu_entries();
        let view = self.view();
        let width = dp(MENU_WIDTH_DP).min(view.width);
        let item = dp(if self.profile.touch_first {
            MENU_ITEM_TOUCH_DP
        } else {
            MENU_ITEM_DP
        });
        let height = 2.0 * dp(MENU_PADDING_DP) + item * list.len() as f64;
        // The chip's bottom-left corner (the face's inset corner when no chip shows).
        let chip = if chrome.chip.width > 0.0 {
            chrome.chip
        } else {
            let inset = dp(CHIP_INSET_DP);
            Rect::new(inset, inset, 0.0, chip_height(&self.profile))
        };
        let corner = chrome
            .transform
            .try_map(Point::new(chip.x, chip.y + chip.height))?;
        let x = corner.x.min(view.width - width).max(0.0);
        let y = (corner.y + dp(MENU_GAP_DP))
            .min(view.height - height)
            .max(0.0);
        let entries = list
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let top = y + dp(MENU_PADDING_DP) + item * index as f64;
                (entry, Rect::new(x, top, width, item))
            })
            .collect();
        Some(MenuChrome {
            panel: Rect::new(x, y, width, height * self.menu.slide.clamp(0.0, 1.0)),
            entries,
        })
    }

    /// Clear all's rect in the view (`rows::clear_all_rect` of `clear_all_size`).
    pub fn clear_all_rect(&self) -> Rect {
        rows::clear_all_rect(self.view(), self.clear_all_size, self.dp())
    }

    /// The button under a point of the view (the topmost), `None` for none.
    pub fn chrome_at(&self, x: f64, y: f64) -> Option<ChromeTarget> {
        self.chrome_targets_at(x, y).into_iter().next()
    }

    /// Every button whose hit area holds a point of the view, topmost first (the menu's entries, the selected cover's
    /// chip and close button, Clear all, the rows' dismiss buttons), through the inverse of each item's transform; a
    /// point whose inverse mapping has `w ≤ 0` hits nothing there. Only buttons that show and take taps
    /// ([`Overview::chrome_visible`]) are hit.
    pub fn chrome_targets_at(&self, x: f64, y: f64) -> Vec<ChromeTarget> {
        let point = Point::new(x, y);
        let mut targets = Vec::new();
        // The menu, over everything: an entry where it lies inside the panel's slide.
        if let Some(menu) = self.menu_chrome() {
            for (entry, rect) in &menu.entries {
                let target = ChromeTarget::Menu(entry.clone());
                if menu.panel.contains(x, y) && rect.contains(x, y) && self.chrome_visible(&target)
                {
                    targets.push(target);
                }
            }
        }
        // The selected cover's buttons, in its face's coordinates.
        if let Some(chrome) = self.cover_chrome()
            && let Some(local) = chrome.transform.unmap(point)
        {
            let close = ChromeTarget::CloseWindow {
                row: chrome.row,
                address: chrome.address.clone(),
            };
            if button_hit_area(chrome.close, &self.profile).contains(local.x, local.y)
                && self.chrome_visible(&close)
            {
                targets.push(close);
            }
            let chip = ChromeTarget::WindowChip {
                row: chrome.row,
                address: chrome.address.clone(),
            };
            if chip_hit_area(chrome.chip, &self.profile).contains(local.x, local.y)
                && self.chrome_visible(&chip)
            {
                targets.push(chip);
            }
        }
        if self.clear_all_rect().contains(x, y) && self.chrome_visible(&ChromeTarget::ClearAll) {
            targets.push(ChromeTarget::ClearAll);
        }
        // The rows' dismiss buttons, the front row first.
        for row in self.row_draw_order().into_iter().rev() {
            let RowRef::Desk(index) = row else {
                continue;
            };
            let Some(chrome) = self.row_chrome(index as i64) else {
                continue;
            };
            if !chrome.dismiss_enabled {
                continue;
            }
            if let Some(local) = chrome.transform.unmap(point)
                && button_hit_area(chrome.dismiss, &self.profile).contains(local.x, local.y)
            {
                targets.push(ChromeTarget::Dismiss(index as i64));
            }
        }
        targets
    }

    /// Whether a button shows and takes taps now: Clear all past half its opacity (the chrome) with desks; a row's
    /// dismiss button while the row shows and is not committed; the selected cover's chip and close button while the
    /// overview is Open with its chrome more than half in; a menu entry of the open menu past half its slide.
    pub fn chrome_visible(&self, target: &ChromeTarget) -> bool {
        match target {
            ChromeTarget::ClearAll => !self.desks.is_empty() && self.chrome > 0.5,
            ChromeTarget::Dismiss(index) => self
                .row_chrome(*index)
                .is_some_and(|chrome| chrome.dismiss_enabled),
            ChromeTarget::WindowChip { row, address } => {
                self.chrome_enabled()
                    && self.cover_chrome().is_some_and(|chrome| {
                        chrome.row == *row && chrome.address == *address && chrome.chip.width > 0.0
                    })
            }
            ChromeTarget::CloseWindow { row, address } => {
                self.chrome_enabled()
                    && self
                        .cover_chrome()
                        .is_some_and(|chrome| chrome.row == *row && chrome.address == *address)
            }
            ChromeTarget::Menu(entry) => {
                self.chrome_enabled()
                    && self.menu.slide > 0.5
                    && self
                        .menu_chrome()
                        .is_some_and(|menu| menu.entries.iter().any(|(listed, _)| listed == entry))
            }
        }
    }
}
