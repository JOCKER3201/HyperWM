// HyperWM: the keys of docs/OVERVIEW.md section 13.2 item 7 (Return launches
// the selected window, Escape goes back; the Menu key or Shift+F10 opens the selected window's menu, inside which Up,
// Down, Return and Escape act and Escape closes only the menu; Delete closes the selected window; Shift+Up and
// Shift+Down move it to the desk above or below, silently; Home and End select the row's first and last window; Tab
// and Shift+Tab act as Right and Left; Left and Right move between the selected desk's windows, Up and Down between
// desks). What Return and Escape do is ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (`press_key`'s Return and Escape: `leave_home` before a launch,
//   `back`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: keys arrive as xkb keysyms with the keyboard's modifiers from the compositor while the overview holds the
// keyboard (docs/OVERVIEW.md section 1 item 3); presses and repeats count, releases are not passed. The carousel's
// focus ring (`move_focus`, `focus_rect`, `show_focus`, Delete dismissing the focused desk) is replaced by the
// selection.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14. The architect wrote the keysyms and the
// signature.

//! Keys.

use crate::input::Modifiers;
use crate::model::entries;
use crate::overview::{Cx, MenuEntry, Overview, Phase};

/// The keysyms the overview takes (xkbcommon's values).
pub mod keysyms {
    pub const ESCAPE: u32 = 0xff1b;
    pub const LEFT: u32 = 0xff51;
    pub const UP: u32 = 0xff52;
    pub const RIGHT: u32 = 0xff53;
    pub const DOWN: u32 = 0xff54;
    pub const HOME: u32 = 0xff50;
    pub const END: u32 = 0xff57;
    pub const TAB: u32 = 0xff09;
    pub const ISO_LEFT_TAB: u32 = 0xfe20;
    pub const RETURN: u32 = 0xff0d;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const SPACE: u32 = 0x0020;
    pub const DELETE: u32 = 0xffff;
    pub const BACKSPACE: u32 = 0xff08;
    /// The Menu key (`XKB_KEY_Menu`).
    pub const MENU: u32 = 0xff67;
    pub const F10: u32 = 0xffc7;
}

impl Overview {
    /// `pressKey(keysym)` with the keyboard's `modifiers`: whether the overview took the key (docs/OVERVIEW.md section
    /// 13.2 item 7).
    ///
    /// Only while Open (Escape is always taken). With the window menu open its keys come first and it takes every key
    /// (`menu_key`). Otherwise: Return launches the selected window (the add-desk row adds a desk, a selected empty
    /// row launches its desk); Escape goes back; the Menu key or Shift+F10 opens the selected window's menu; Delete
    /// closes the selected window; Shift+Up and Shift+Down move it to the desk above or below, silently (Shift+Down
    /// from the lowest desk to a new desk while the add-desk row shows); Home and End select the row's first and last
    /// window; Tab and Shift+Tab act as Right and Left; Left and Right move between the selected row's windows, Up and
    /// Down between the rows (down to the add-desk row). A key of the map that has nothing to do is still taken; Shift
    /// changes only Tab, F10, Up and Down; the other modifiers change nothing.
    pub fn press_key(&mut self, cx: &mut Cx, keysym: u32, modifiers: Modifiers) -> bool {
        if self.phase != Phase::Open {
            return keysym == keysyms::ESCAPE;
        }
        if self.menu.open() {
            return self.menu_key(cx, keysym);
        }
        let shift = modifiers.shift;
        match keysym {
            keysyms::ESCAPE => self.back(cx),
            keysyms::RETURN | keysyms::KP_ENTER => self.activate_selection(cx),
            keysyms::MENU => self.open_selected_menu(cx),
            keysyms::F10 if shift => self.open_selected_menu(cx),
            keysyms::DELETE => {
                if let Some(window) = self.selected_window() {
                    self.close_cover(cx, &window);
                }
            }
            keysyms::UP if shift => self.move_selected_to(cx, 1),
            keysyms::DOWN if shift => self.move_selected_to(cx, -1),
            keysyms::UP => self.step_row(1),
            keysyms::DOWN => self.step_row(-1),
            keysyms::LEFT | keysyms::ISO_LEFT_TAB => self.step_cover(-1),
            keysyms::TAB if shift => self.step_cover(-1),
            keysyms::RIGHT | keysyms::TAB => self.step_cover(1),
            keysyms::HOME => self.select_cover(self.selected_row(), 0),
            keysyms::END => {
                let row = self.selected_row();
                if let Some(last) = self.row(row).and_then(|r| r.covers.len().checked_sub(1)) {
                    self.select_cover(row, last);
                }
            }
            _ => return false,
        }
        true
    }

    /// Return: the selected window launches (`leave_home` first: the overview closes onto it); the add-desk row adds a
    /// desk; a selected row without windows launches its desk.
    fn activate_selection(&mut self, cx: &mut Cx) {
        let row = self.selected_row();
        if row < 0 {
            self.add_desk(cx);
        } else if self.desk_at(row).is_some() {
            let window = self.selected_window().unwrap_or_default();
            self.leave_home(cx);
            self.launch(cx, row, &window);
        }
    }

    /// The Menu key and Shift+F10: the selected window's menu, opened by a key.
    fn open_selected_menu(&mut self, cx: &mut Cx) {
        if let Some(window) = self.selected_window() {
            self.open_menu(cx, &window, true);
        }
    }

    /// Up (1) and Down (-1): the row above or below, none past either end.
    fn step_row(&mut self, by: i64) {
        let target = self.selected_row() + by;
        if (self.first_row()..=self.last_row()).contains(&target) {
            self.select_row(target);
        }
    }

    /// Right (1) and Left (-1): the next cover that way in the selected row, none past either end.
    fn step_cover(&mut self, by: i64) {
        let row = self.selected_row();
        let len = self.row(row).map_or(0, |row| row.covers.len() as i64);
        if let Some(current) = self.selected_cover(row) {
            let target = current as i64 + by;
            if (0..len).contains(&target) {
                self.select_cover(row, target as usize);
            }
        }
    }

    /// Shift+Up (1) and Shift+Down (-1): the selected window moves to the desk above or below, silently
    /// (`move_to_desk`); below the lowest desk is "New desktop" while the add-desk row shows; above the top nothing.
    fn move_selected_to(&mut self, cx: &mut Cx, by: i64) {
        let row = self.selected_row();
        let Some(window) = self.selected_window() else {
            return;
        };
        let target = row + by;
        let entry = if let Some(desk) = self.desk_at(target) {
            MenuEntry::Desk {
                key: desk.desk.key.clone(),
                label: entries::desk_label(&desk.desk.name),
            }
        } else if target == -1 && self.add_desk_side().is_some() {
            MenuEntry::NewDesktop
        } else {
            return;
        };
        self.move_to_desk(cx, &window, &entry);
    }
}
