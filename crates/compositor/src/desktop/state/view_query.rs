// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The query holds its tracker by reference (`ViewQuery<'a>`); the builder methods take `self` by value.
// `full_match` is the regex crate anchored on both ends; an invalid pattern matches nothing.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;
use hyperwm_utils::string::string::trim;

use crate::desktop::desktop_types::{LayerSurfaceSp, ViewSp, WindowSp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::view_state_tracker::IViewStateTracker;
use crate::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::desktop::view::layer_surface::LayerSurface;
use crate::desktop::view::view::{IView, ViewType};
use crate::desktop::view::window::window::{Window, WindowHints};
use crate::protocols::core::compositor::WlSurfaceResource;

/// Whether the pattern matches the whole text.
pub(crate) fn full_match(text: &str, pattern: &str) -> bool {
    match regex::Regex::new(&format!("^(?:{pattern})$")) {
        Ok(re) => re.is_match(text),
        Err(_) => false,
    }
}

/// The mode of focusing a window (local to the selector lookup).
#[derive(Clone, Copy, PartialEq, Eq)]
enum FocusWindowMode {
    ClassRegex,
    InitialClassRegex,
    TitleRegex,
    InitialTitleRegex,
    TagRegex,
    StableId,
    Address,
    Pid,
}

/// The view query.
pub struct ViewQuery<'a> {
    /// The tracker.
    tracker: &'a dyn IViewStateTracker,

    /// The type.
    type_: Option<ViewType>,
    /// The surface.
    surface: Option<Sp<WlSurfaceResource>>,
    /// The handle.
    handle: Option<u32>,
    /// The selector.
    selector: Option<String>,

    /// The urgent.
    urgent: bool,
    /// The force focus.
    force_focus: bool,
    /// The mapped only.
    mapped_only: bool,
}

impl<'a> ViewQuery<'a> {
    /// Creates the query of a tracker.
    pub fn new(tracker: &'a dyn IViewStateTracker) -> ViewQuery<'a> {
        ViewQuery {
            tracker,
            type_: None,
            surface: None,
            handle: None,
            selector: None,
            urgent: false,
            force_focus: false,
            mapped_only: false,
        }
    }

    /// Queries by view type.
    pub fn type_(mut self, type_: ViewType) -> Self {
        self.type_ = Some(type_);
        self
    }

    /// Queries by surface.
    pub fn surface(mut self, surface: Sp<WlSurfaceResource>) -> Self {
        self.surface = Some(surface);
        self
    }

    /// Queries by handle.
    pub fn handle(mut self, handle: u32) -> Self {
        self.handle = Some(handle);
        self
    }

    /// Queries by selector.
    pub fn selector(mut self, selector: &str) -> Self {
        self.selector = Some(selector.to_string());
        self
    }

    /// Queries for the urgent window.
    pub fn urgent(mut self) -> Self {
        self.urgent = true;
        self
    }

    /// Forces the focus.
    pub fn force_focus(mut self) -> Self {
        self.force_focus = true;
        self
    }

    /// Whether to query only mapped views (true by default).
    pub fn mapped_only(mut self, mapped_only: bool) -> Self {
        self.mapped_only = mapped_only;
        self
    }

    /// Runs the query.
    pub fn run(self) -> ViewSp {
        if self.handle.is_some() {
            return upcast_window(self.by_handle());
        }

        if self.selector.is_some() {
            return upcast_window(self.by_selector());
        }

        if self.urgent {
            return upcast_window(self.urgent_window());
        }

        if self.force_focus {
            return upcast_window(self.force_focus_window());
        }

        if self.surface.is_some() {
            return self.by_surface();
        }

        Sp::default()
    }

    /// Runs the query for windows.
    pub fn run_window(self) -> WindowSp {
        Window::from_view(&self.run())
    }

    /// Runs the query for layer surfaces.
    pub fn run_layer(self) -> LayerSurfaceSp {
        LayerSurface::from_view(self.run())
    }

    /// Looks a view up by handle.
    fn by_handle(&self) -> WindowSp {
        let handle = self.handle.unwrap();
        for w in self.tracker.windows() {
            if !self.window_matches_common(&w) {
                continue;
            }

            if (w.addr() as u64 & 0xFFFF_FFFF) as u32 == handle {
                return w;
            }
        }

        Sp::null()
    }

    /// Looks a view up by selector.
    fn by_selector(&self) -> WindowSp {
        let selector = self.selector.clone().unwrap();
        let regexp = trim(&selector);

        if regexp.starts_with("active") {
            return focus_state().window();
        } else if regexp.starts_with("floating") || regexp.starts_with("tiled") {
            if !focus_state().window().valid() {
                return Sp::null();
            }

            let float = regexp.starts_with("floating");

            for w in self.tracker.windows() {
                if !w.mapped()
                    || w.is_floating() != float
                    || w.workspace.get() != focus_state().window().workspace.get()
                    || w.has_input_blocked_reasons_besides(
                        FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN,
                    )
                {
                    continue;
                }

                return w;
            }

            return Sp::null();
        }

        let mut mode = FocusWindowMode::ClassRegex;

        let mut regex_check = String::new();
        let mut match_check = String::new();
        if let Some(rest) = regexp.strip_prefix("class:") {
            regex_check = rest.to_string();
        } else if let Some(rest) = regexp.strip_prefix("initialclass:") {
            mode = FocusWindowMode::InitialClassRegex;
            regex_check = rest.to_string();
        } else if let Some(rest) = regexp.strip_prefix("title:") {
            mode = FocusWindowMode::TitleRegex;
            regex_check = rest.to_string();
        } else if let Some(rest) = regexp.strip_prefix("initialtitle:") {
            mode = FocusWindowMode::InitialTitleRegex;
            regex_check = rest.to_string();
        } else if let Some(rest) = regexp.strip_prefix("tag:") {
            mode = FocusWindowMode::TagRegex;
            regex_check = rest.to_string();
        } else if let Some(rest) = regexp.strip_prefix("stableid:") {
            mode = FocusWindowMode::StableId;
            match_check = rest.to_string();
        } else if let Some(rest) = regexp.strip_prefix("address:") {
            mode = FocusWindowMode::Address;
            match_check = rest.to_string();
        } else if let Some(rest) = regexp.strip_prefix("pid:") {
            mode = FocusWindowMode::Pid;
            match_check = rest.to_string();
        }

        for w in self.tracker.windows() {
            if !w.mapped() {
                continue;
            }

            if !self.window_matches_common(&w) {
                continue;
            }

            match mode {
                FocusWindowMode::ClassRegex => {
                    let window_class = w.metadata().app_id();
                    if !full_match(&window_class, &regex_check) {
                        continue;
                    }
                }
                FocusWindowMode::InitialClassRegex => {
                    let initial_window_class = w.metadata().initial_app_id();
                    if !full_match(&initial_window_class, &regex_check) {
                        continue;
                    }
                }
                FocusWindowMode::TitleRegex => {
                    let window_title = w.metadata().title();
                    if !full_match(&window_title, &regex_check) {
                        continue;
                    }
                }
                FocusWindowMode::InitialTitleRegex => {
                    let initial_window_title = w.metadata().initial_title();
                    if !full_match(&initial_window_title, &regex_check) {
                        continue;
                    }
                }
                FocusWindowMode::TagRegex => {
                    let tag_matched = w.rule_applicator.tag_keeper.with(|keeper| {
                        keeper
                            .get_tags()
                            .iter()
                            .any(|t| full_match(t, &regex_check))
                    });
                    if !tag_matched {
                        continue;
                    }
                }
                FocusWindowMode::StableId => {
                    let stable_id = format!("{:x}", w.metadata().stable_id());
                    if match_check != stable_id {
                        continue;
                    }
                }
                FocusWindowMode::Address => {
                    let addr = format!("0x{:x}", w.addr());
                    if match_check != addr {
                        continue;
                    }
                }
                FocusWindowMode::Pid => {
                    let pid = format!("{}", w.backend().pid());
                    if match_check != pid {
                        continue;
                    }
                }
            }

            return w;
        }

        Sp::null()
    }

    /// The urgent window.
    fn urgent_window(&self) -> WindowSp {
        for w in self.tracker.windows() {
            if !self.window_matches_common(&w) {
                continue;
            }

            if w.mapped() && (w.hints.get() & WindowHints::URGENT).any() {
                return w;
            }
        }

        Sp::null()
    }

    /// The window with the forced focus.
    fn force_focus_window(&self) -> WindowSp {
        for w in self.tracker.windows() {
            if !self.window_matches_common(&w) {
                continue;
            }

            if !w.mapped()
                || !w.accepts_input()
                || !w.workspace.valid()
                || !w.workspace.pin().visible()
            {
                continue;
            }

            if !w.rule_applicator.stay_focused().borrow().value_or_default() {
                continue;
            }

            return w;
        }

        Sp::null()
    }

    /// Looks a view up by surface.
    fn by_surface(&self) -> ViewSp {
        let surface = self.surface.clone().unwrap();
        if !surface.valid() || !surface.desktop_surface.valid() {
            return Sp::default();
        }

        let view = surface.desktop_surface.pin().view();
        if view.valid() && self.type_matches(&view) {
            return view;
        }

        if self.type_.is_none() || self.type_ == Some(ViewType::LayerSurface) {
            let ls = self.layer_by_surface();
            return hyperwm_utils::upcast!(ls, dyn crate::desktop::view::view::IView);
        }

        Sp::default()
    }

    /// Looks a layer surface up by surface.
    fn layer_by_surface(&self) -> LayerSurfaceSp {
        let surface = self.surface.clone().unwrap();
        let mut result = (surface.clone(), false);

        for ls in self.tracker.layers() {
            if !ls.mapped() {
                continue;
            }

            let layer_surface_surface = ls.layer_surface.pin().surface.get().lock();
            if layer_surface_surface == surface {
                return ls;
            }

            layer_surface_surface.breadthfirst(
                &mut |surf: Sp<WlSurfaceResource>, _offset: &Vector2D| {
                    if surf == result.0 {
                        result.1 = true;
                    }
                },
            );

            if result.1 {
                return ls;
            }
        }

        Sp::null()
    }

    /// Whether the view matches the queried type.
    fn type_matches(&self, view: &ViewSp) -> bool {
        view.valid() && (self.type_.is_none() || Some(view.type_()) == self.type_)
    }

    /// Whether the window matches the criteria common to all selectors.
    fn window_matches_common(&self, window: &WindowSp) -> bool {
        if !window.valid() {
            return false;
        }

        if self.type_.is_some_and(|t| t != ViewType::Window) {
            return false;
        }

        if self.mapped_only && !window.mapped() {
            return false;
        }

        true
    }
}

/// A window converts to a view in the results of `run()`.
fn upcast_window(w: WindowSp) -> ViewSp {
    if !w.valid() {
        return Sp::default();
    }
    hyperwm_utils::upcast!(w, dyn crate::desktop::view::view::IView)
}
