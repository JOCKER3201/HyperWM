// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `IFadeout` is the trait `IFadeout: IGeometric`; each fadeout embeds a `GeometricAnimated` (its real position and size) and implements `IGeometric` with `impl_geometric_animated!`. The members shared by every fadeout live in `FadeoutBase` (docs/CONVENTIONS.md, section 6); they are `pub` so implementors outside the crate (tests) can fill them.
// `framebuffer_mode` is the variant of `framebuffer` for a scene mode.
// The kind of fadeout source and its information are `FadeoutSource` and the struct `FadeoutSourceInfo` (docs/CONVENTIONS.md, section 12).

use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Sp};

use crate::desktop::desktop_types::{MonitorWp, WorkspaceWp};
use crate::desktop::view::types::geometric::IGeometric;
use crate::render::framebuffer::IFramebuffer;
use crate::render::scene::scene_selection::{SceneMode, scene_includes_shell};

/// The fadeout plane.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FadeoutPlane {
    #[default]
    LayerBackground = 0,
    LayerBottom,
    WindowTiled,
    WindowFloating,
    LayerTop,
    WindowOverFullscreen,
    LayerOverlay,
    Popup,
    /// Workspace scene placement only; snapshots retain their monitor plane.
    WindowPinned,
}

/// The fadeout source.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FadeoutSource {
    #[default]
    Unknown,
    Window,
    Layer,
}

/// The snapshot origin of a fadeout, independent of the legacy
/// monitor workspace filter.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FadeoutSourceInfo {
    pub type_: FadeoutSource,
    pub workspace: WorkspaceWp,
    /// Floating, output-global window (including its popups).
    pub pinned: bool,
    pub no_screen_share: bool,
}

/// The fadeout pre blur.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadeoutPreBlur {
    pub box_: CBox,
    pub round: i32,
    pub rounding_power: f32,
    pub xray: bool,
    pub alpha: f32,
}

impl Default for FadeoutPreBlur {
    fn default() -> Self {
        FadeoutPreBlur {
            box_: CBox::default(),
            round: 0,
            rounding_power: 2.0,
            xray: false,
            alpha: 1.0,
        }
    }
}

/// The fadeout texture blur.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadeoutTextureBlur {
    pub enabled: bool,
    pub alpha: f32,
    pub force_blend: bool,
    pub ignore_alpha: Option<f32>,
    pub block_blur_optimization: Option<bool>,
}

impl Default for FadeoutTextureBlur {
    fn default() -> Self {
        FadeoutTextureBlur {
            enabled: false,
            alpha: 1.0,
            force_blend: false,
            ignore_alpha: None,
            block_blur_optimization: None,
        }
    }
}

/// The fadeout render effects.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FadeoutRenderEffects {
    pub dim_around_alpha: f32,
    pub pre_blur: Option<FadeoutPreBlur>,
    pub texture_blur: FadeoutTextureBlur,
}

/// The data members shared by every fadeout.
pub struct FadeoutBase {
    /// The framebuffer.
    pub framebuffer: Mut<Sp<dyn IFramebuffer>>,
    /// Neutral window pixels only; never a fallback
    /// for the monitor snapshot.
    pub workspace_framebuffer: Mut<Sp<dyn IFramebuffer>>,
    /// The workspace.
    pub workspace: Mut<WorkspaceWp>,
    /// The effects.
    pub effects: Mut<FadeoutRenderEffects>,
    /// The source.
    pub source: Mut<FadeoutSourceInfo>,
}

impl Default for FadeoutBase {
    fn default() -> Self {
        FadeoutBase {
            framebuffer: Mut::new(Sp::default()),
            workspace_framebuffer: Mut::new(Sp::default()),
            workspace: Mut::new(WorkspaceWp::default()),
            effects: Mut::new(FadeoutRenderEffects::default()),
            source: Mut::new(FadeoutSourceInfo::default()),
        }
    }
}

/// `IFadeout::effects()`'s base body.
pub fn i_fadeout_effects_base(this: &(impl IFadeout + ?Sized)) -> FadeoutRenderEffects {
    this.fadeout_base().effects.get()
}

/// `IFadeout::source()`'s base body.
pub fn i_fadeout_source_base(this: &(impl IFadeout + ?Sized)) -> FadeoutSourceInfo {
    let source = this.fadeout_base().source.get();
    if source.type_ != FadeoutSource::Unknown {
        return source;
    }

    match this.plane() {
        FadeoutPlane::WindowTiled
        | FadeoutPlane::WindowFloating
        | FadeoutPlane::WindowOverFullscreen => FadeoutSourceInfo {
            type_: FadeoutSource::Window,
            workspace: this.fadeout_base().workspace.get(),
            ..FadeoutSourceInfo::default()
        },
        FadeoutPlane::LayerBackground
        | FadeoutPlane::LayerBottom
        | FadeoutPlane::LayerTop
        | FadeoutPlane::LayerOverlay => FadeoutSourceInfo {
            type_: FadeoutSource::Layer,
            ..FadeoutSourceInfo::default()
        },
        _ => FadeoutSourceInfo::default(),
    }
}

/// The fadeout.
pub trait IFadeout: IGeometric {
    /// The embedded protected members.
    fn fadeout_base(&self) -> &FadeoutBase;

    /// The monitor.
    fn monitor(&self) -> MonitorWp;

    /// `workspace()`. Never override.
    fn workspace(&self) -> WorkspaceWp {
        self.fadeout_base().workspace.get()
    }

    /// The plane.
    fn plane(&self) -> FadeoutPlane;

    /// The z index of the fadeout (required).
    fn z_index(&self) -> i32;

    /// `framebuffer()`. Never override.
    fn framebuffer(&self) -> Sp<dyn IFramebuffer> {
        self.fadeout_base().framebuffer.get()
    }

    /// The framebuffer for a scene mode. Never
    /// override.
    fn framebuffer_mode(&self, mode: SceneMode) -> Sp<dyn IFramebuffer> {
        if mode == SceneMode::Monitor {
            return self.fadeout_base().framebuffer.get();
        }

        let source = self.source();
        if source.type_ == FadeoutSource::Window {
            return self.fadeout_base().workspace_framebuffer.get();
        }

        if source.type_ == FadeoutSource::Layer && scene_includes_shell(mode) {
            return self.fadeout_base().framebuffer.get();
        }

        Sp::default()
    }

    /// The render box of the fadeout (required).
    fn render_box(&self) -> CBox;

    /// The alpha.
    fn alpha(&self) -> f32;

    /// HyperWM: the clip of the drawn snapshot in the monitor's pixels (an
    /// empty box: none). Only a window fadeout the embedded shell's unmap
    /// effect holds has one (its `WindowTransform`'s clip).
    fn clip_box(&self) -> CBox {
        CBox::default()
    }

    /// The done.
    fn done(&self) -> bool;

    /// The effects.
    fn effects(&self) -> FadeoutRenderEffects {
        i_fadeout_effects_base(self)
    }

    /// The source.
    fn source(&self) -> FadeoutSourceInfo {
        i_fadeout_source_base(self)
    }
}
