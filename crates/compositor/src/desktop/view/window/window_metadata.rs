// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The window id counter is thread-local, as every global is (docs/CONVENTIONS.md, section 5).

use std::cell::Cell;

use hyperwm_utils::memory::{Mut, Object};

thread_local! {
    /// The counter the window ids come from.
    static WINDOW_ID_COUNTER: Cell<u64> = const { Cell::new(0x18000000) };
}

/// The window metadata.
pub struct WindowMetadata {
    /// The title.
    title: Mut<String>,
    /// The app id.
    app_id: Mut<String>,
    /// The initial title.
    initial_title: Mut<String>,
    /// The initial app id.
    initial_app_id: Mut<String>,
    /// The stable id.
    stable_id: u64,
}

impl Default for WindowMetadata {
    fn default() -> Self {
        WindowMetadata::new()
    }
}

impl Object for WindowMetadata {}
hyperwm_utils::impl_castable!(WindowMetadata);

impl WindowMetadata {
    /// Creates the window metadata.
    pub fn new() -> WindowMetadata {
        let stable_id = WINDOW_ID_COUNTER.with(|c| {
            let id = c.get();
            c.set(id.wrapping_add(1));
            id
        });

        WindowMetadata {
            title: Mut::new(String::new()),
            app_id: Mut::new(String::new()),
            initial_title: Mut::new(String::new()),
            initial_app_id: Mut::new(String::new()),
            stable_id,
        }
    }

    /// The title.
    pub fn title(&self) -> String {
        self.title.get()
    }

    /// The app id.
    pub fn app_id(&self) -> String {
        self.app_id.get()
    }

    /// The initial title.
    pub fn initial_title(&self) -> String {
        self.initial_title.get()
    }

    /// The initial app id.
    pub fn initial_app_id(&self) -> String {
        self.initial_app_id.get()
    }

    /// The stable id.
    pub fn stable_id(&self) -> u64 {
        self.stable_id
    }

    /// The initialize on first map.
    pub fn initialize_on_first_map(&self, title: &str, app_id: &str) {
        self.title.set(title.to_string());
        self.initial_title.set(self.title.get());
        self.initial_app_id.set(app_id.to_string());
    }

    /// Updates the title.
    pub fn update_title(&self, title: &str) -> bool {
        if *self.title.borrow() == title {
            return false;
        }

        self.title.set(title.to_string());
        true
    }

    /// Updates the app id.
    pub fn update_app_id(&self, app_id: &str) -> bool {
        if *self.app_id.borrow() == app_id {
            return false;
        }

        self.app_id.set(app_id.to_string());
        true
    }
}
