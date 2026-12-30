// HyperWM: the window menu (docs/OVERVIEW.md sections 13.1 item 5 and 13.2 items 1, 2 and 7).
// It slides out from the window chip at the selected cover's top-left corner, as Android's task menu does, with "Move
// to desktop", which opens the monitor's desks by their labels with "New desktop" at the end. Up, Down, Return and
// Escape act in it while it is open; Escape closes only the menu. Written from that description. Part of
// hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

//! The window menu: opening, its entries, its keys and its taps.

use crate::model::entries;
use crate::overview::keys::keysyms;
use crate::overview::{Cx, MenuEntry, MenuLevel, MenuState, Overview, Phase};

impl Overview {
    /// Opens the menu of the selected window `address` (its chip's tap, the Menu key, Shift+F10): only the selected
    /// cover of the selected row has one (docs/OVERVIEW.md section 13.2 item 1); `keyboard` when a key opened it (the
    /// keyboard focus shows on its first entry). Nothing happens while the overview is not Open or `address` is not
    /// the selected window; the slide starts from where it is (a Behavior).
    pub fn open_menu(&mut self, cx: &mut Cx, address: &str, keyboard: bool) {
        if self.phase != Phase::Open || address.is_empty() {
            return;
        }
        if self.selected_window().as_deref() != Some(address) {
            return;
        }
        let Some(row) = self.row(self.selected_row()).map(|row| row.key.clone()) else {
            return;
        };
        self.menu = MenuState {
            address: address.to_owned(),
            row,
            level: MenuLevel::Main,
            focus: 0,
            keyboard,
            slide: self.menu.slide,
        };
        self.sync_bindings(cx.now);
    }

    /// Closes the menu (Escape inside it, a press beside it, the window gone, the overview leaving). The slide goes
    /// back in from where it is at the next step (`sync_bindings`).
    pub fn close_menu(&mut self) {
        let slide = self.menu.slide;
        self.menu = MenuState {
            slide,
            ..MenuState::default()
        };
    }

    /// The entries of the list that shows: "Move to desktop", "Fullscreen" and "Kill" on the main list; the monitor's
    /// desks other than the
    /// window's by their labels, top row first, then "New desktop" (when the desk model has a number for one) on the
    /// desks' list; none while closed.
    pub fn menu_entries(&self) -> Vec<MenuEntry> {
        match self.menu.level {
            MenuLevel::Closed => Vec::new(),
            MenuLevel::Main => vec![
                MenuEntry::MoveToDesktop,
                MenuEntry::Fullscreen,
                MenuEntry::Kill,
            ],
            MenuLevel::Desks => {
                // The top row is the highest index (docs/OVERVIEW.md section 14.4.1).
                let mut list: Vec<MenuEntry> = self
                    .desks
                    .iter()
                    .rev()
                    .filter(|desk| desk.desk.key != self.menu.row)
                    .map(|desk| MenuEntry::Desk {
                        key: desk.desk.key.clone(),
                        label: entries::desk_label(&desk.desk.name),
                    })
                    .collect();
                if self.add_desk_side().is_some() {
                    list.push(MenuEntry::NewDesktop);
                }
                list
            }
        }
    }

    /// A key while the menu is open (docs/OVERVIEW.md section 13.2 item 7): Up and Down move its keyboard focus (which
    /// shows from then on), Return activates the focused entry, Escape closes the menu alone; any other key is taken
    /// and does nothing. Whether the menu took it (always, while it is open).
    pub fn menu_key(&mut self, cx: &mut Cx, keysym: u32) -> bool {
        if !self.menu.open() {
            return false;
        }
        let entries = self.menu_entries();
        match keysym {
            keysyms::UP => {
                self.menu.keyboard = true;
                self.menu.focus = self.menu.focus.saturating_sub(1);
            }
            keysyms::DOWN => {
                self.menu.keyboard = true;
                let last = entries.len().saturating_sub(1);
                self.menu.focus = (self.menu.focus + 1).min(last);
            }
            keysyms::RETURN | keysyms::KP_ENTER => {
                if let Some(entry) = entries.get(self.menu.focus) {
                    let entry = entry.clone();
                    self.activate_menu_entry(cx, &entry);
                }
            }
            keysyms::ESCAPE => {
                self.close_menu();
                self.sync_bindings(cx.now);
            }
            _ => {}
        }
        true
    }

    /// An entry chosen (tapped, or Return on it): "Move to desktop" opens the desks' list (its keyboard focus on the
    /// first desk); a desk or "New desktop" closes the menu and moves the window there (`Overview::move_to_desk`);
    /// "Fullscreen" closes the menu and launches the window, which goes fullscreen when it gets the keyboard; "Kill"
    /// closes the menu and kills the window's process. An entry the open list does not hold does nothing.
    pub fn activate_menu_entry(&mut self, cx: &mut Cx, entry: &MenuEntry) {
        if !self.menu.open() || !self.menu_entries().contains(entry) {
            return;
        }
        match entry {
            MenuEntry::MoveToDesktop => {
                self.menu.level = MenuLevel::Desks;
                self.menu.focus = 0;
            }
            MenuEntry::Desk { .. } | MenuEntry::NewDesktop => {
                let address = self.menu.address.clone();
                self.close_menu();
                self.sync_bindings(cx.now);
                self.move_to_desk(cx, &address, entry);
            }
            MenuEntry::Fullscreen => {
                let address = self.menu.address.clone();
                let row = self.selected_row();
                self.close_menu();
                self.sync_bindings(cx.now);
                if row >= 0 && self.desk_at(row).is_some() {
                    self.leave_home(cx);
                    self.launch(cx, row, &address);
                    self.launch_fullscreen = true;
                }
            }
            MenuEntry::Kill => {
                let address = self.menu.address.clone();
                self.close_menu();
                self.sync_bindings(cx.now);
                self.kill_window(cx, &address);
            }
        }
    }
}
